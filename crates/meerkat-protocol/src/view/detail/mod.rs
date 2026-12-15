//! Conversation projections and configuration selections. Unknown display enums retain their wire value;
//! they never acquire a successful/approved meaning by default. Explicitly unknown values
//! that collide with a known wire code serialize as UNSPECIFIED rather than promoting it.
macro_rules! display_enum {
    ($name:ident, $wire:path, [$($variant:ident),+ $(,)?]) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($variant,)+ Unknown(i32) }
        impl From<i32> for $name {
            fn from(value: i32) -> Self {
                use $wire as Wire;
                match Wire::try_from(value) {
                    $(Ok(Wire::$variant) => Self::$variant,)+
                    _ => Self::Unknown(value),
                }
            }
        }
        impl From<$name> for i32 {
            fn from(value: $name) -> Self {
                use $wire as Wire;
                match value { $($name::$variant => Wire::$variant as i32,)+ $name::Unknown(value) => match Wire::try_from(value) {
                        $(Ok(Wire::$variant) => 0,)+
                        _ => value,
                    } }
            }
        }
    };
}

mod activity;
mod configuration;
mod message;
mod page;
mod pending;
mod projects;
mod resource;
mod worktree;

pub use activity::*;
pub use configuration::*;
pub use message::*;
pub use page::*;
pub use pending::*;
pub use resource::*;

pub use worktree::*;

pub use projects::*;

mod management;
pub use management::*;

mod lifecycle;
pub use lifecycle::*;
mod preview;
pub use preview::*;

mod observation;
pub use observation::*;

mod remote;
pub use remote::*;

mod presentation_state;
pub use presentation_state::*;

mod usage;
pub use usage::*;

mod metrics;
pub use metrics::*;
