//! BLE 传输与会话管理。
//!
//! 设计要点：
//! - 同一时刻只有一个在途命令；所有写操作经过 `transact` 的互斥连接锁串行执行。
//! - 每条命令最多等待 2 秒，收到匹配 opcode 的 ACK 或对应查询事件才继续。
//! - 通知任务独立接收 0xD0 周期上报并立即发给前端；其他通知交给等待中的命令。
//! - 连接丢失通过 `ble://disconnected` 事件通知前端，由前端执行自动重连。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use btleplug::api::{
    Central, CharPropFlags, Characteristic, CentralState, Manager as _, Peripheral as _,
    ScanFilter, WriteType,
};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures_util::StreamExt;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, Mutex};
use tokio::time::timeout;

use crate::error::AppError;
use crate::logging::{hex, LogStore};
use crate::protocol::*;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const SCAN_DURATION: Duration = Duration::from_millis(4_000);
const RECONNECT_SCAN_DURATION: Duration = Duration::from_millis(2_500);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub address: String,
    pub name: String,
    pub rssi: Option<i16>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSession {
    pub address: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStatus {
    pub connected: bool,
    pub address: Option<String>,
    pub name: Option<String>,
}

#[derive(Clone)]
pub struct BleManager {
    inner: Arc<BleInner>,
    app: AppHandle,
    logs: LogStore,
}

struct BleInner {
    connection: Mutex<Option<ActiveConnection>>,
    /// 跨多条协议命令的高层事务锁（如整首上传、整首读取、批量初始化）。
    /// 在途命令由 `connection` 锁保证串行；该锁防止其他高层流程插入歌曲 staging。
    flow_lock: Mutex<()>,
    connected: AtomicBool,
    generation: AtomicU64,
    manual_disconnect: AtomicBool,
    adapter: Mutex<Option<Adapter>>,
    scan_lock: Mutex<()>,
    connect_lock: Mutex<()>,
}

struct ActiveConnection {
    peripheral: Peripheral,
    write_char: Characteristic,
    notify_char: Characteristic,
    /// 命令响应通道；通知任务写入，`transact` 在持有 connection 锁时读取。
    rx: mpsc::Receiver<Vec<u8>>,
    generation: u64,
    address: String,
    name: String,
}

#[derive(Clone, Copy)]
struct Expect {
    opcode: u8,
    /// `None` 表示等待同名 ACK（status=OK）；`Some(event)` 表示等待查询响应事件，
    /// 同时仍接受同 opcode 的非零状态 ACK。
    event: Option<u8>,
    label: &'static str,
}

impl Expect {
    fn ack(opcode: u8, label: &'static str) -> Self {
        Self {
            opcode,
            event: None,
            label,
        }
    }

    fn event(opcode: u8, event: u8, label: &'static str) -> Self {
        Self {
            opcode,
            event: Some(event),
            label,
        }
    }
}

impl BleManager {
    pub fn new(app: AppHandle, logs: LogStore) -> Self {
        Self {
            inner: Arc::new(BleInner {
                connection: Mutex::new(None),
                flow_lock: Mutex::new(()),
                connected: AtomicBool::new(false),
                generation: AtomicU64::new(0),
                manual_disconnect: AtomicBool::new(false),
                adapter: Mutex::new(None),
                scan_lock: Mutex::new(()),
                connect_lock: Mutex::new(()),
            }),
            app,
            logs,
        }
    }

    /// 获取高层事务锁。Tauri 命令包装层对“单命令流程”获取此锁；
    /// `upload_song` 内部自行获取，避免嵌套加锁。
    pub async fn lock_flow(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.inner.flow_lock.lock().await
    }

    pub async fn connection_status(&self) -> ConnectionStatus {
        let conn = self.inner.connection.lock().await;
        match conn.as_ref() {
            Some(c) if self.inner.connected.load(Ordering::SeqCst) => ConnectionStatus {
                connected: true,
                address: Some(c.address.clone()),
                name: Some(c.name.clone()),
            },
            _ => ConnectionStatus {
                connected: false,
                address: None,
                name: None,
            },
        }
    }

    async fn get_adapter(&self) -> Result<Adapter, AppError> {
        if let Some(adapter) = self.inner.adapter.lock().await.clone() {
            return Ok(adapter);
        }
        let manager = Manager::new()
            .await
            .map_err(|e| AppError::Ble(format!("初始化 BLE 管理器失败：{e}")))?;
        let adapters = manager
            .adapters()
            .await
            .map_err(|e| AppError::Ble(format!("枚举蓝牙适配器失败：{e}")))?;
        let adapter = adapters.into_iter().next().ok_or_else(|| {
            AppError::Ble("未找到蓝牙适配器，请确认电脑支持 BLE 且蓝牙已开启".to_string())
        })?;
        *self.inner.adapter.lock().await = Some(adapter.clone());
        Ok(adapter)
    }

    fn adapter_powered_off(state: &btleplug::Result<CentralState>) -> bool {
        matches!(state, Ok(CentralState::PoweredOff))
    }

    /// 扫描附近的 Ai-WB2-MusicBox。返回按信号强度降序排列的设备。
    pub async fn scan(&self) -> Result<Vec<DeviceInfo>, AppError> {
        let _scan_guard = self.inner.scan_lock.lock().await;
        let adapter = self.get_adapter().await?;
        if Self::adapter_powered_off(&adapter.adapter_state().await) {
            return Err(AppError::Ble(
                "蓝牙未开启，请先在 Windows 设置中打开蓝牙".to_string(),
            ));
        }
        self.logs
            .info(&self.app, format!("开始扫描 {DEVICE_NAME}（约 4 秒）…"));
        adapter
            .start_scan(ScanFilter::default())
            .await
            .map_err(|e| AppError::Ble(format!("启动 BLE 扫描失败：{e}")))?;
        tokio::time::sleep(SCAN_DURATION).await;
        let peripherals = adapter
            .peripherals()
            .await
            .map_err(|e| AppError::Ble(format!("读取扫描结果失败：{e}")))?;
        let _ = adapter.stop_scan().await;

        let mut found: BTreeMap<String, DeviceInfo> = BTreeMap::new();
        for peripheral in peripherals {
            let props = match peripheral.properties().await {
                Ok(Some(p)) => p,
                _ => continue,
            };
            let name = props.local_name.unwrap_or_default();
            let lower = name.to_ascii_lowercase();
            let service_match = props.services.contains(&SERVICE_UUID);
            let name_match = name.eq_ignore_ascii_case(DEVICE_NAME) || lower.contains("musicbox");
            if !name_match && !service_match {
                continue;
            }
            let address = props.address.to_string().to_uppercase();
            let device = DeviceInfo {
                address: address.clone(),
                name: if name.trim().is_empty() {
                    DEVICE_NAME.to_string()
                } else {
                    name
                },
                rssi: props.rssi,
            };
            let replace = found
                .get(&address)
                .map(|old| device.rssi.unwrap_or(i16::MIN) > old.rssi.unwrap_or(i16::MIN))
                .unwrap_or(true);
            if replace {
                found.insert(address, device);
            }
        }
        let mut devices: Vec<DeviceInfo> = found.into_values().collect();
        devices.sort_by_key(|d| std::cmp::Reverse(d.rssi.unwrap_or(i16::MIN)));
        if devices.is_empty() {
            self.logs.warn(
                &self.app,
                "扫描结束，未发现 Ai-WB2-MusicBox。请确认设备已上电并正在广播（未被其他主机连接）。",
            );
        } else {
            self.logs
                .info(&self.app, format!("扫描结束，发现 {} 台目标设备", devices.len()));
        }
        Ok(devices)
    }

    async fn find_peripheral(
        &self,
        adapter: &Adapter,
        address: &str,
    ) -> Result<Peripheral, AppError> {
        let normalized = address.trim();
        let find = |peripherals: Vec<Peripheral>| -> Option<Peripheral> {
            peripherals.into_iter().find(|p| {
                p.id().to_string().eq_ignore_ascii_case(normalized)
                    || p.address().to_string().eq_ignore_ascii_case(normalized)
            })
        };
        let existing = adapter
            .peripherals()
            .await
            .map_err(|e| AppError::Ble(format!("读取外设列表失败：{e}")))?;
        if let Some(p) = find(existing) {
            return Ok(p);
        }
        // 自动重连时句柄可能不在缓存里：短扫一次再找。
        let _ = adapter.start_scan(ScanFilter::default()).await;
        tokio::time::sleep(RECONNECT_SCAN_DURATION).await;
        let refreshed = adapter
            .peripherals()
            .await
            .map_err(|e| AppError::Ble(format!("读取外设列表失败：{e}")))?;
        let _ = adapter.stop_scan().await;
        find(refreshed).ok_or_else(|| {
            AppError::Ble(format!(
                "未找到设备 {address}，它可能已断电、超出范围或正在被其他主机连接"
            ))
        })
    }

    /// 连接设备、发现 GATT 特征并订阅 Notify。
    pub async fn connect(&self, address: &str) -> Result<DeviceSession, AppError> {
        let address = address.trim().to_string();
        if address.is_empty() {
            return Err(AppError::Other("缺少设备地址".to_string()));
        }
        let _connect_guard = self.inner.connect_lock.lock().await;
        let adapter = self.get_adapter().await?;

        // 清除旧连接与旧通知任务，旧任务的退出事件会因为 generation 不匹配而被忽略。
        let old = self.inner.connection.lock().await.take();
        if let Some(old) = old {
            let _ = old.peripheral.disconnect().await;
        }
        let generation = self.inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.inner.manual_disconnect.store(false, Ordering::SeqCst);
        self.inner.connected.store(false, Ordering::SeqCst);

        let peripheral = self.find_peripheral(&adapter, &address).await?;
        let name = peripheral
            .properties()
            .await
            .ok()
            .flatten()
            .and_then(|p| p.local_name)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| DEVICE_NAME.to_string());

        self.logs.info(&self.app, format!("正在连接 {name}（{address}）…"));
        let already_connected = peripheral.is_connected().await.unwrap_or(false);
        if !already_connected {
            match timeout(CONNECT_TIMEOUT, peripheral.connect()).await {
                Err(_) => {
                    let _ = peripheral.disconnect().await;
                    return Err(AppError::Ble(format!(
                        "连接 {address} 超时（{} 秒）",
                        CONNECT_TIMEOUT.as_secs()
                    )));
                }
                Ok(Err(e)) => {
                    return Err(AppError::Ble(format!(
                        "连接 {address} 失败：{e}（请确认设备未被其他主机占用）"
                    )))
                }
                Ok(Ok(())) => {}
            }
        }

        let setup_result: Result<(Characteristic, Characteristic), AppError> = async {
            timeout(Duration::from_secs(10), peripheral.discover_services())
                .await
                .map_err(|_| AppError::Ble("发现 GATT 服务超时（10 秒）".to_string()))?
                .map_err(|e| AppError::Ble(format!("发现 GATT 服务失败：{e}")))?;
            let chars = peripheral.characteristics();
            let write_char = chars
                .iter()
                .find(|c| c.uuid == WRITE_UUID && c.service_uuid == SERVICE_UUID)
                .cloned()
                .ok_or_else(|| {
                    AppError::Ble(format!(
                        "未找到写入特征 {WRITE_UUID_STR}，请确认固件服务 UUID"
                    ))
                })?;
            let notify_char = chars
                .iter()
                .find(|c| c.uuid == NOTIFY_UUID && c.service_uuid == SERVICE_UUID)
                .cloned()
                .ok_or_else(|| {
                    AppError::Ble(format!(
                        "未找到通知特征 {NOTIFY_UUID_STR}，请确认固件服务 UUID"
                    ))
                })?;
            let can_write = write_char.properties.contains(CharPropFlags::WRITE_WITHOUT_RESPONSE)
                || write_char.properties.contains(CharPropFlags::WRITE);
            if !can_write {
                return Err(AppError::Ble("写入特征不支持 Write / Write Without Response".into()));
            }
            if !notify_char.properties.contains(CharPropFlags::NOTIFY) {
                return Err(AppError::Ble("通知特征不支持 Notify".into()));
            }
            Ok((write_char, notify_char))
        }
        .await;
        let (write_char, notify_char) = match setup_result {
            Ok(chars) => chars,
            Err(e) => {
                let _ = peripheral.disconnect().await;
                return Err(e);
            }
        };

        let mut notifications = match peripheral.notifications().await {
            Ok(stream) => stream,
            Err(e) => {
                let _ = peripheral.disconnect().await;
                return Err(AppError::Ble(format!("打开 Notify 流失败：{e}")));
            }
        };
        if let Err(e) = peripheral.subscribe(&notify_char).await {
            let _ = peripheral.disconnect().await;
            return Err(AppError::Ble(format!(
                "订阅 Notify 失败：{e}（固件未订阅时无法返回 ACK）"
            )));
        }
        self.logs
            .info(&self.app, "GATT 服务已发现，Notify 已订阅（CCC=0x0001）");

        let (tx, rx) = mpsc::channel::<Vec<u8>>(128);
        {
            let mut guard = self.inner.connection.lock().await;
            *guard = Some(ActiveConnection {
                peripheral: peripheral.clone(),
                write_char,
                notify_char: notify_char.clone(),
                rx,
                generation,
                address: address.clone(),
                name: name.clone(),
            });
        }
        self.inner.connected.store(true, Ordering::SeqCst);

        let manager = self.clone();
        let task_address = address.clone();
        let monitor_peripheral = peripheral.clone();
        tauri::async_runtime::spawn(async move {
            // btleplug 在 Windows 上的通知流本身不会因链路断开而结束，
            // 因此同时以 800 ms 周期检查连接状态，确保意外掉线能触发自动重连。
            let mut ticker = tokio::time::interval(Duration::from_millis(800));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            ticker.tick().await; // 消耗 interval 的立即到期首拍
            loop {
                if manager.inner.generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                tokio::select! {
                    maybe_notification = notifications.next() => {
                        match maybe_notification {
                            Some(notification) => {
                                if notification.uuid == NOTIFY_UUID {
                                    manager
                                        .handle_notification(generation, &notification.value, &tx)
                                        .await;
                                }
                            }
                            None => break,
                        }
                    }
                    _ = ticker.tick() => {
                        if !monitor_peripheral.is_connected().await.unwrap_or(false) {
                            break;
                        }
                    }
                }
            }
            manager.handle_stream_closed(generation, &task_address).await;
        });

        self.logs
            .info(&self.app, format!("已连接 {name}（{address}）"));
        let _ = self.app.emit(
            "ble://status",
            serde_json::json!({
                "connected": true,
                "address": address,
                "name": name,
                "manual": false,
                "reason": "连接成功"
            }),
        );
        Ok(DeviceSession { address, name })
    }

    pub async fn disconnect(&self) -> Result<(), AppError> {
        let _connect_guard = self.inner.connect_lock.lock().await;
        self.inner.manual_disconnect.store(true, Ordering::SeqCst);
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        self.inner.connected.store(false, Ordering::SeqCst);
        let removed = self.inner.connection.lock().await.take();
        if let Some(conn) = removed {
            let _ = timeout(Duration::from_secs(2), conn.peripheral.unsubscribe(&conn.notify_char)).await;
            let _ = conn.peripheral.disconnect().await;
            self.logs
                .info(&self.app, format!("已断开与 {}（{}）的连接", conn.name, conn.address));
            let _ = self.app.emit(
                "ble://disconnected",
                serde_json::json!({
                    "address": conn.address,
                    "manual": true,
                    "reason": "用户主动断开"
                }),
            );
        }
        Ok(())
    }

    async fn handle_notification(&self, generation: u64, data: &[u8], tx: &mpsc::Sender<Vec<u8>>) {
        if self.inner.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        self.logs
            .push(&self.app, "rx", format!("RX {} 字节", data.len()), Some(hex(data)));

        // 温湿度通知可能在任何时刻到来，包括没有命令等待响应时。
        if data.first() == Some(&EVT_ENV) {
            match decode_env(data) {
                Ok(reading) => {
                    let _ = self.app.emit("ble://env", &reading);
                }
                Err(e) => {
                    self.logs
                        .error(&self.app, format!("收到格式错误的温湿度通知：{e}"));
                }
            }
            // 周期上报在没有命令等待时可能堆积：非阻塞投递，满了就丢弃旧周期包。
            // GET_ENV 的响应到达前 `transact` 会清空队列，因此这里一定有空间。
            let _ = tx.try_send(data.to_vec());
            return;
        }
        let _ = tx.send(data.to_vec()).await;
    }

    async fn handle_stream_closed(&self, generation: u64, address: &str) {
        if self.inner.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        let removed = {
            let mut guard = self.inner.connection.lock().await;
            let matches = guard
                .as_ref()
                .map(|c| c.generation == generation)
                .unwrap_or(false);
            if matches {
                guard.take()
            } else {
                None
            }
        };
        if removed.is_none() {
            return;
        }
        self.inner.connected.store(false, Ordering::SeqCst);
        if self.inner.manual_disconnect.load(Ordering::SeqCst) {
            return;
        }
        self.logs.warn(
            &self.app,
            "BLE 连接已断开（设备重启、断电、超出范围或链路超时）",
        );
        let _ = self.app.emit(
            "ble://disconnected",
            serde_json::json!({
                "address": address,
                "manual": false,
                "reason": "连接已断开（设备断电、超出范围或重启）"
            }),
        );
    }

    /// 发送一帧并等待匹配 ACK / 查询事件；整个流程持有连接互斥锁。
    async fn transact(&self, frame: Vec<u8>, expect: Expect) -> Result<Vec<u8>, AppError> {
        let mut guard = self.inner.connection.lock().await;
        let conn = guard.as_mut().ok_or_else(|| {
            AppError::NotConnected("尚未连接设备，请先扫描并连接 Ai-WB2-MusicBox".to_string())
        })?;
        if !conn.peripheral.is_connected().await.unwrap_or(false) {
            return Err(AppError::NotConnected(
                "BLE 连接已断开，请等待自动重连或重新连接设备".to_string(),
            ));
        }
        // 丢弃上一条超时命令可能遗留的通知，避免误当成当前响应。
        while conn.rx.try_recv().is_ok() {}

        self.logs.push(
            &self.app,
            "tx",
            format!("发送 {}（{} 字节）", expect.label, frame.len()),
            Some(hex(&frame)),
        );
        conn.peripheral
            .write(&conn.write_char, &frame, WriteType::WithoutResponse)
            .await
            .map_err(|e| AppError::Ble(format!("写入 {} 失败：{e}", expect.label)))?;

        let deadline = tokio::time::Instant::now() + Duration::from_millis(COMMAND_TIMEOUT_MS);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                let message = format!(
                    "{} 超时：{} ms 内未收到 ACK/响应",
                    expect.label, COMMAND_TIMEOUT_MS
                );
                self.logs.error(&self.app, message.clone());
                return Err(AppError::Timeout(message));
            }
            let packet = match timeout(remaining, conn.rx.recv()).await {
                Err(_) => {
                    let message = format!(
                        "{} 超时：{} ms 内未收到 ACK/响应",
                        expect.label, COMMAND_TIMEOUT_MS
                    );
                    self.logs.error(&self.app, message.clone());
                    return Err(AppError::Timeout(message));
                }
                Ok(None) => {
                    return Err(AppError::NotConnected(
                        "通知通道已关闭，BLE 连接可能已断开".to_string(),
                    ))
                }
                Ok(Some(packet)) => packet,
            };

            if packet.first() == Some(&EVT_ACK) {
                let ack = match Ack::decode(&packet) {
                    Ok(ack) => ack,
                    Err(e) => {
                        self.logs
                            .warn(&self.app, format!("忽略格式错误的 ACK：{e}"));
                        continue;
                    }
                };
                if ack.opcode != expect.opcode {
                    self.logs.warn(
                        &self.app,
                        format!(
                            "忽略迟到或非预期的 ACK：opcode=0x{:02X} status=0x{:02X}（当前等待 0x{:02X} {}）",
                            ack.opcode, ack.status, expect.opcode, expect.label
                        ),
                    );
                    continue;
                }
                ack.ok()?;
                if let Some(event) = expect.event {
                    return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                        "{} 只返回了 OK ACK，没有返回 0x{event:02X} 查询响应",
                        expect.label
                    ))));
                }
                return Ok(packet);
            }

            if let Some(event) = expect.event {
                if packet.first() == Some(&event) {
                    return Ok(packet);
                }
            }
            self.logs.warn(
                &self.app,
                format!(
                    "忽略非预期通知（等待 {} 的 0x{:02X} 响应）：{}",
                    expect.label,
                    expect.event.unwrap_or(EVT_ACK),
                    hex(&packet)
                ),
            );
        }
    }

    fn emit_progress(
        &self,
        slot: u8,
        sent: u16,
        total: u16,
        attempt: u8,
        stage: &str,
        message: impl Into<String>,
    ) {
        let _ = self.app.emit(
            "song://progress",
            serde_json::json!({
                "slot": slot,
                "sent": sent,
                "total": total,
                "attempt": attempt,
                "stage": stage,
                "message": message.into()
            }),
        );
    }

    // -----------------------------------------------------------------------
    // 时间
    // -----------------------------------------------------------------------

    /// 用本机当前本地时间对时，并用 GET_TIME 核对 valid=1。
    pub async fn sync_time(&self) -> Result<DeviceTime, AppError> {
        let now = DeviceTime::now_local()?;
        let frame = now.encode_set()?;
        self.transact(frame, Expect::ack(OP_SET_TIME, "SET_TIME")).await?;
        let device = self.get_time().await?;
        if !device.valid {
            return Err(AppError::Protocol(ProtocolError::Unexpected(
                "SET_TIME 已确认，但 GET_TIME 仍返回 valid=0".to_string(),
            )));
        }
        self.logs.info(
            &self.app,
            format!(
                "对时成功，设备时间 {:04}-{:02}-{:02} {:02}:{:02}:{:02}（星期 {}）",
                device.year,
                device.month,
                device.day,
                device.hour,
                device.minute,
                device.second,
                device.weekday
            ),
        );
        Ok(device)
    }

    pub async fn get_time(&self) -> Result<DeviceTime, AppError> {
        let response = self
            .transact(vec![OP_GET_TIME], Expect::event(OP_GET_TIME, EVT_TIME, "GET_TIME"))
            .await?;
        Ok(DeviceTime::decode_event(&response)?)
    }

    // -----------------------------------------------------------------------
    // 闹钟
    // -----------------------------------------------------------------------

    pub async fn set_alarm(&self, index: u8, alarm: &Alarm) -> Result<(), AppError> {
        let frame = alarm.encode_set(index)?;
        let response = self
            .transact(frame, Expect::ack(OP_SET_ALARM, "SET_ALARM"))
            .await?;
        let ack = Ack::decode(&response)?;
        let aux = ack.ok()?;
        if aux != index as u16 {
            return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                "SET_ALARM ACK aux={aux} 与请求的 index={index} 不一致"
            ))));
        }
        Ok(())
    }

    pub async fn get_alarm(&self, index: u8) -> Result<Alarm, AppError> {
        if index as usize >= ALARM_SLOTS {
            return Err(AppError::Protocol(ProtocolError::BadParam(format!(
                "闹钟索引 {index} 越界，应在 0~15"
            ))));
        }
        let response = self
            .transact(
                vec![OP_GET_ALARM, index],
                Expect::event(OP_GET_ALARM, EVT_ALARM, "GET_ALARM"),
            )
            .await?;
        let (got_index, alarm) = Alarm::decode_event(&response)?;
        if got_index != index {
            return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                "GET_ALARM 请求 index={index}，响应却是 index={got_index}"
            ))));
        }
        Ok(alarm)
    }

    // -----------------------------------------------------------------------
    // 歌曲
    // -----------------------------------------------------------------------

    pub async fn get_song_info(&self, slot: u8) -> Result<SongInfo, AppError> {
        // 先用编码函数做槽位范围校验。
        let _ = encode_song_commit(slot)?;
        let response = self
            .transact(
                vec![OP_GET_SONG_INFO, slot],
                Expect::event(OP_GET_SONG_INFO, EVT_SONG_INFO, "GET_SONG_INFO"),
            )
            .await?;
        let info = decode_song_info(&response)?;
        if info.slot != slot {
            return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                "GET_SONG_INFO 请求 slot={slot}，响应却是 slot={}",
                info.slot
            ))));
        }
        Ok(info)
    }

    /// 读取完整歌曲：先 GET_SONG_INFO，再按 4 音符一块循环 SONG_READ。
    pub async fn read_song(&self, slot: u8) -> Result<Song, AppError> {
        let info = self.get_song_info(slot).await?;
        if !info.valid {
            return Err(AppError::Protocol(ProtocolError::DeviceError {
                status: 0x04,
                status_name: status_name(0x04),
                detail: status_description(0x04),
            }));
        }
        let expected = info.note_count as usize;
        let mut notes: Vec<Note> = Vec::with_capacity(expected);
        let mut rounds = 0usize;
        while notes.len() < expected {
            rounds += 1;
            if rounds > MAX_NOTES / MAX_CHUNK_NOTES + 1 {
                return Err(AppError::Protocol(ProtocolError::Unexpected(
                    "SONG_READ 分块次数异常，已中止读取".to_string(),
                )));
            }
            let start = notes.len() as u16;
            let request = encode_song_read(slot, start)?;
            let response = self
                .transact(
                    request,
                    Expect::event(OP_SONG_READ, EVT_SONG_DATA, "SONG_READ"),
                )
                .await?;
            let (got_slot, got_start, chunk) = decode_song_data(&response)?;
            if got_slot != slot || got_start != start {
                return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                    "SONG_READ 请求 slot={slot} start={start}，响应却是 slot={got_slot} start={got_start}"
                ))));
            }
            if notes.len() + chunk.len() > expected {
                return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                    "SONG_READ 返回的音符超过声明数量 {expected}"
                ))));
            }
            notes.extend(chunk);
        }
        if notes.len() != expected {
            return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                "歌曲实际读取到 {} 个音符，与声明数量 {expected} 不一致",
                notes.len()
            ))));
        }
        let song = Song {
            name: info.name,
            notes,
        };
        song.validate()?;
        Ok(song)
    }

    async fn upload_attempt(
        &self,
        slot: u8,
        song: &Song,
        total: u16,
        attempt: u8,
    ) -> Result<(), AppError> {
        // 1. SONG_BEGIN（擦除 Flash 扇区并进入 staging）。
        self.emit_progress(slot, 0, total, attempt, "begin", "正在擦除槽位并开始上传…");
        let begin = song.encode_begin(slot)?;
        self.transact(begin, Expect::ack(OP_SONG_BEGIN, "SONG_BEGIN")).await?;

        // 2. SONG_DATA，每块最多 4 个音符。
        let mut start: u16 = 0;
        while (start as usize) < song.notes.len() {
            let remain = song.notes.len() - start as usize;
            let n = remain.min(MAX_CHUNK_NOTES);
            let frame = song.encode_chunk(slot, start, n)?;
            let response = self
                .transact(frame, Expect::ack(OP_SONG_DATA, "SONG_DATA"))
                .await?;
            let ack = Ack::decode(&response)?;
            let aux = ack.ok()?;
            let expected_next = start + n as u16;
            if aux != expected_next {
                return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                    "SONG_DATA 应返回下一序号 {expected_next}，实际 aux={aux}（序号不连续）"
                ))));
            }
            start = expected_next;
            self.emit_progress(slot, start, total, attempt, "data", "正在分块写入音符…");
        }

        // 3. SONG_COMMIT。
        self.emit_progress(slot, total, total, attempt, "commit", "正在提交并校验歌曲…");
        let response = self
            .transact(
                encode_song_commit(slot)?,
                Expect::ack(OP_SONG_COMMIT, "SONG_COMMIT"),
            )
            .await?;
        let ack = Ack::decode(&response)?;
        let aux = ack.ok()?;
        if aux != total {
            return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                "SONG_COMMIT ACK aux={aux} 与音符总数 {total} 不一致"
            ))));
        }

        // 4. 读回元数据核对。
        self.emit_progress(slot, total, total, attempt, "verify", "正在核对名称与音符数…");
        let info = self.get_song_info(slot).await?;
        let expected_name = decode_name(&encode_name(&song.name)?);
        if !info.valid || info.note_count != total || info.name != expected_name {
            return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                "上传后校验失败：设备返回 valid={} count={} name=\"{}\"，期望 count={total} name=\"{expected_name}\"",
                info.valid, info.note_count, info.name
            ))));
        }
        Ok(())
    }

    /// 覆盖上传一首歌。若该槽正在播放会先 STOP_MUSIC；任意失败会从 SONG_BEGIN 整首重试一次。
    pub async fn upload_song(&self, slot: u8, song: &Song) -> Result<SongInfo, AppError> {
        let _flow_guard = self.lock_flow().await;
        song.validate()?;
        let total = song.notes.len() as u16;
        let _ = song.encode_begin(slot)?;

        // 播放 / 编辑互斥：如该槽正在播放，先停止。
        let status = self.get_play_status().await?;
        if status.playing && status.slot == Some(slot) {
            self.logs.info(
                &self.app,
                format!("歌曲槽 {slot} 正在播放，编辑前先发送 STOP_MUSIC"),
            );
            self.stop_music().await?;
        }

        let mut last_error: Option<AppError> = None;
        for attempt in 1..=2u8 {
            self.logs.info(
                &self.app,
                format!(
                    "开始向槽 {slot} 上传歌曲“{}”：{} 步（第 {attempt}/2 次）",
                    song.name, total
                ),
            );
            match self.upload_attempt(slot, song, total, attempt).await {
                Ok(()) => {
                    self.emit_progress(slot, total, total, attempt, "done", "上传并校验成功");
                    self.logs.info(
                        &self.app,
                        format!("槽 {slot} 上传成功：“{}” {total} 步，已读回校验", song.name),
                    );
                    return self.get_song_info(slot).await;
                }
                Err(e) => {
                    let retryable = !e.is_disconnected() && attempt == 1;
                    if retryable {
                        self.logs.warn(
                            &self.app,
                            format!("上传中断：{e}；将从 SONG_BEGIN 重新开始整首上传（1 次重试）"),
                        );
                        self.emit_progress(
                            slot,
                            0,
                            total,
                            attempt,
                            "retry",
                            format!("上传中断，将重新开始：{e}"),
                        );
                        last_error = Some(e);
                        tokio::time::sleep(Duration::from_millis(180)).await;
                    } else {
                        self.emit_progress(slot, 0, total, attempt, "error", e.to_string());
                        return Err(e);
                    }
                }
            }
        }
        Err(last_error
            .unwrap_or_else(|| AppError::Other("上传失败但未记录到具体错误".to_string())))
    }

    pub async fn delete_song(&self, slot: u8) -> Result<(), AppError> {
        let frame = encode_song_delete(slot)?;
        let status = self.get_play_status().await?;
        if status.playing && status.slot == Some(slot) {
            self.logs.info(
                &self.app,
                format!("歌曲槽 {slot} 正在播放，删除前先发送 STOP_MUSIC"),
            );
            self.stop_music().await?;
        }
        self.transact(frame, Expect::ack(OP_SONG_DELETE, "SONG_DELETE"))
            .await?;
        self.logs.info(&self.app, format!("已删除歌曲槽 {slot}"));
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 温湿度
    // -----------------------------------------------------------------------

    pub async fn get_env(&self) -> Result<EnvReading, AppError> {
        let response = self
            .transact(vec![OP_GET_ENV], Expect::event(OP_GET_ENV, EVT_ENV, "GET_ENV"))
            .await?;
        Ok(decode_env(&response)?)
    }

    pub async fn set_env_interval(&self, interval_ms: u32) -> Result<(), AppError> {
        let frame = encode_set_env_interval(interval_ms)?;
        self.transact(
            frame.to_vec(),
            Expect::ack(OP_SET_ENV_INTERVAL, "SET_ENV_INTERVAL"),
        )
        .await?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // LED
    // -----------------------------------------------------------------------

    pub async fn get_led(&self) -> Result<LedConfig, AppError> {
        let response = self
            .transact(vec![OP_GET_LED], Expect::event(OP_GET_LED, EVT_LED, "GET_LED"))
            .await?;
        Ok(LedConfig::decode_event(&response)?)
    }

    pub async fn set_led(&self, config: &LedConfig) -> Result<(), AppError> {
        let frame = config.encode_set()?;
        self.transact(frame.to_vec(), Expect::ack(OP_SET_LED, "SET_LED"))
            .await?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 播放
    // -----------------------------------------------------------------------

    pub async fn play_song(&self, slot: u8, loop_enabled: bool) -> Result<u16, AppError> {
        let frame = encode_play_song(slot, loop_enabled)?;
        let response = self
            .transact(frame.to_vec(), Expect::ack(OP_PLAY_SONG, "PLAY_SONG"))
            .await?;
        let ack = Ack::decode(&response)?;
        let count = ack.ok()?;
        if count == 0 || count as usize > MAX_NOTES {
            return Err(AppError::Protocol(ProtocolError::Unexpected(format!(
                "PLAY_SONG ACK aux={count} 不是有效音符数（1~{MAX_NOTES}）"
            ))));
        }
        self.logs.info(
            &self.app,
            format!(
                "开始播放槽 {slot}（{}，{count} 步）",
                if loop_enabled { "循环" } else { "单次" }
            ),
        );
        Ok(count)
    }

    pub async fn stop_music(&self) -> Result<(), AppError> {
        self.transact(
            vec![OP_STOP_MUSIC],
            Expect::ack(OP_STOP_MUSIC, "STOP_MUSIC"),
        )
        .await?;
        self.logs.info(&self.app, "已发送 STOP_MUSIC，蜂鸣器静音");
        Ok(())
    }

    pub async fn get_play_status(&self) -> Result<PlayStatus, AppError> {
        let response = self
            .transact(
                vec![OP_GET_PLAY_STATUS],
                Expect::event(OP_GET_PLAY_STATUS, EVT_PLAY_STATUS, "GET_PLAY_STATUS"),
            )
            .await?;
        Ok(decode_play_status(&response)?)
    }
}
