use thiserror::Error;

use crate::protocol::ProtocolError;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    Protocol(#[from] ProtocolError),
    #[error("{0}")]
    NotConnected(String),
    #[error("{0}")]
    Timeout(String),
    #[error("蓝牙通信失败：{0}")]
    Ble(String),
    #[error("本机文件操作失败：{0}")]
    File(String),
    #[error("{0}")]
    Other(String),
}

impl AppError {
    pub fn is_disconnected(&self) -> bool {
        matches!(self, Self::NotConnected(_))
    }
}

