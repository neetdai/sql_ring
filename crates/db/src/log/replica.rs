//! 主从事件：选择主库 / 从库、切换、故障。
//!
//! 记录“主从情况”只表示记录当前连接使用的读写角色；读写分离路由是独立功能范围。
//! 地址字段要求调用方传入**已脱敏**的地址，不得包含用户名、密码或查询参数。
//! feature `tracing` 关闭时这里的入口全部为空操作。

use std::fmt;

/// 数据库连接的角色：主库或从库。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// 主库：承担写入。
    Primary,
    /// 从库：只读副本。
    Replica,
}

impl Role {
    /// 角色的稳定小写名称，用于日志字段。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Replica => "replica",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 为一次操作选择了目标角色。
///
/// `addr` 必须已脱敏；`reason` 说明选择原因（读写分离策略、故障降级等）。
pub fn selected(role: Role, addr: &str, reason: &str) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_REPLICA,
        tracing::Level::DEBUG,
        role = role.as_str(),
        addr,
        reason,
        "选择数据库角色"
    );
}

/// 在角色之间切换（例如主库故障后切到从库，或恢复后切回主库）。
///
/// `addr` 是切换后目标角色的脱敏地址；`reason` 说明切换原因。
pub fn switched(from: Role, to: Role, addr: &str, reason: &str) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_REPLICA,
        tracing::Level::INFO,
        from_role = from.as_str(),
        to_role = to.as_str(),
        addr,
        reason,
        "切换数据库角色"
    );
}

/// 目标角色发生故障（连接失败、探测失败等）。
///
/// `addr` 必须已脱敏；`error` 是故障原因。
pub fn failed(role: Role, addr: &str, error: &dyn std::error::Error) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_REPLICA,
        tracing::Level::WARN,
        role = role.as_str(),
        addr,
        error = %error,
        "数据库角色故障"
    );
}
