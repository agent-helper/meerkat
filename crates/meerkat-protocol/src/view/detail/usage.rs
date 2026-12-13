//! The plan usage of the account an Agent's CLI is logged in with on a Host, as the Agent
//! itself reads it with that login.
use super::super::{HostIdentity, OperationFailure, ProtocolError, Provider, validate_text};
use crate::v1 as pb;

display_enum!(
    AccountUsageState,
    pb::AccountUsageState,
    [Loading, Ready, Failed]
);
display_enum!(UsageWindowKind, pb::UsageWindowKind, [FiveHour, Weekly]);

/// At most this many windows in one account's usage.
pub const MAX_USAGE_WINDOWS: usize = 16;
/// The highest share of a window the wire may carry: an Agent may report a window run past
/// its limit, never this far.
const MAX_PERCENT: f64 = 1000.;

/// A share of a window, in hundredths of a percent: `1250` is 12.5%.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UsedPercent(u32);
impl UsedPercent {
    /// `percent` (0–100, more when over the limit) when finite and in range.
    pub fn new(percent: f64) -> Option<Self> {
        (percent.is_finite() && (0. ..=MAX_PERCENT).contains(&percent))
            .then(|| Self((percent * 100.).round() as u32))
    }
    pub fn percent(self) -> f64 {
        f64::from(self.0) / 100.
    }
}

/// One plan window: how much of it is used and when it starts over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageWindow {
    pub kind: UsageWindowKind,
    /// What the window is limited to when not the whole plan ("Opus", a Codex limit's
    /// name); `None` for the plan's own windows.
    pub scope: Option<String>,
    pub used: UsedPercent,
    /// Unix seconds.
    pub resets_at: Option<i64>,
    /// Minutes; `None` when unknown.
    pub duration_minutes: Option<u32>,
}
impl TryFrom<pb::UsageWindow> for UsageWindow {
    type Error = ProtocolError;
    fn try_from(v: pb::UsageWindow) -> Result<Self, Self::Error> {
        let scope = (!v.scope.is_empty()).then_some(v.scope);
        if let Some(scope) = &scope {
            validate_text(scope, "usage_scope", 128)?;
        }
        Ok(Self {
            kind: v.kind.into(),
            scope,
            used: UsedPercent::new(v.used_percent)
                .ok_or(ProtocolError::InvalidField("used_percent"))?,
            resets_at: v.resets_at,
            duration_minutes: (v.duration_minutes > 0).then_some(v.duration_minutes),
        })
    }
}
impl From<UsageWindow> for pb::UsageWindow {
    fn from(v: UsageWindow) -> Self {
        Self {
            kind: v.kind.into(),
            scope: v.scope.unwrap_or_default(),
            used_percent: v.used.percent(),
            resets_at: v.resets_at,
            duration_minutes: v.duration_minutes.unwrap_or(0),
        }
    }
}

/// What an Agent read of its account's plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountUsage {
    /// As the Agent names it ("pro", "max", "plus").
    pub plan: Option<String>,
    /// `false`: the login has no plan windows (an API key, Bedrock, Vertex).
    pub plan_limits: bool,
    pub windows: Vec<UsageWindow>,
    /// When the Host read it, Unix milliseconds.
    pub read_at_ms: i64,
}
impl TryFrom<pb::AccountUsage> for AccountUsage {
    type Error = ProtocolError;
    fn try_from(v: pb::AccountUsage) -> Result<Self, Self::Error> {
        if v.windows.len() > MAX_USAGE_WINDOWS {
            return Err(ProtocolError::InvalidField("usage_windows"));
        }
        let plan = (!v.plan.is_empty()).then_some(v.plan);
        if let Some(plan) = &plan {
            validate_text(plan, "usage_plan", 64)?;
        }
        if !v.plan_limits && !v.windows.is_empty() {
            return Err(ProtocolError::InvalidField("usage_windows"));
        }
        Ok(Self {
            plan,
            plan_limits: v.plan_limits,
            windows: v
                .windows
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            read_at_ms: v.read_at_ms,
        })
    }
}
impl From<AccountUsage> for pb::AccountUsage {
    fn from(v: AccountUsage) -> Self {
        Self {
            plan: v.plan.unwrap_or_default(),
            plan_limits: v.plan_limits,
            windows: v.windows.into_iter().map(Into::into).collect(),
            read_at_ms: v.read_at_ms,
        }
    }
}

/// A Host's shared read of one Agent's account usage: the last usage read stays while a
/// new read runs or after one failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountUsageView {
    pub identity: HostIdentity,
    pub provider: Provider,
    pub revision: u64,
    pub state: AccountUsageState,
    pub usage: Option<AccountUsage>,
    pub error: Option<OperationFailure>,
}
impl TryFrom<pb::DesktopAccountUsage> for AccountUsageView {
    type Error = ProtocolError;
    fn try_from(v: pb::DesktopAccountUsage) -> Result<Self, Self::Error> {
        let state = AccountUsageState::from(v.state);
        let usage = v.usage.map(TryInto::try_into).transpose()?;
        let error = v.error.map(TryInto::try_into).transpose()?;
        match state {
            AccountUsageState::Ready if usage.is_none() => {
                return Err(ProtocolError::InvalidField("usage"));
            }
            AccountUsageState::Failed if error.is_none() => {
                return Err(ProtocolError::InvalidField("error"));
            }
            _ => {}
        }
        Ok(Self {
            identity: v
                .identity
                .ok_or(ProtocolError::InvalidField("identity"))?
                .try_into()?,
            provider: Provider::try_from(v.provider)?,
            revision: v.revision,
            state,
            usage,
            error,
        })
    }
}
impl From<AccountUsageView> for pb::DesktopAccountUsage {
    fn from(v: AccountUsageView) -> Self {
        Self {
            identity: Some(v.identity.into()),
            provider: pb::Provider::from(v.provider) as i32,
            revision: v.revision,
            state: v.state.into(),
            usage: v.usage.map(Into::into),
            error: v.error.map(Into::into),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(used_percent: f64) -> pb::UsageWindow {
        pb::UsageWindow {
            kind: pb::UsageWindowKind::Weekly as i32,
            scope: "Opus".into(),
            used_percent,
            resets_at: Some(1_793_806_146),
            duration_minutes: 10_080,
        }
    }

    #[test]
    fn a_window_round_trips_and_keeps_hundredths_of_a_percent() {
        let read = UsageWindow::try_from(window(12.345)).unwrap();
        assert_eq!(read.used.percent(), 12.35);
        assert_eq!(read.scope.as_deref(), Some("Opus"));
        assert_eq!(read.duration_minutes, Some(10_080));
        let back = pb::UsageWindow::from(read.clone());
        assert_eq!(UsageWindow::try_from(back).unwrap(), read);
    }

    #[test]
    fn a_share_out_of_range_or_not_a_number_is_refused() {
        for bad in [-1., f64::NAN, f64::INFINITY, 1000.5] {
            assert_eq!(
                UsageWindow::try_from(window(bad)),
                Err(ProtocolError::InvalidField("used_percent")),
                "{bad}"
            );
        }
        assert!(
            UsageWindow::try_from(window(140.)).is_ok(),
            "past the limit"
        );
    }

    #[test]
    fn a_login_without_plan_limits_carries_no_windows() {
        let usage = pb::AccountUsage {
            plan: String::new(),
            plan_limits: false,
            windows: vec![window(1.)],
            read_at_ms: 1,
        };
        assert_eq!(
            AccountUsage::try_from(usage),
            Err(ProtocolError::InvalidField("usage_windows"))
        );
    }

    #[test]
    fn ready_needs_usage_and_failed_needs_an_error() {
        let identity = || {
            Some(pb::HostIdentity {
                host_id: "h".into(),
                epoch: "e".into(),
                ..Default::default()
            })
        };
        let ready = pb::DesktopAccountUsage {
            identity: identity(),
            provider: pb::Provider::Claude as i32,
            state: pb::AccountUsageState::Ready as i32,
            ..Default::default()
        };
        assert_eq!(
            AccountUsageView::try_from(ready),
            Err(ProtocolError::InvalidField("usage"))
        );
        let failed = pb::DesktopAccountUsage {
            identity: identity(),
            provider: pb::Provider::Codex as i32,
            state: pb::AccountUsageState::Failed as i32,
            ..Default::default()
        };
        assert_eq!(
            AccountUsageView::try_from(failed),
            Err(ProtocolError::InvalidField("error"))
        );
    }
}
