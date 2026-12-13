//! A remote Host's computer as one connection sees it: the name its device handshake
//! (`paired`, `ready`) gives, and the way this connection reaches it. Only for showing
//! which computer it is and how it is reached: never an identity (that is the HostId) nor
//! an address to dial (those are the saved routes).

/// Longest name kept, in characters; the rest is cut.
const MAX_NAME_CHARS: usize = 128;

/// The computer a remote Host runs on, as this connection found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostMachine {
    /// Its own name there: the computer name, else its hostname. Never an alias given to
    /// it on a client. Empty when the Host sent none.
    pub name: String,
    /// How this connection reaches it.
    pub route: HostRoute,
}

/// The way one connection reaches a remote Host: the address it really used, rather than
/// every address the computer has (one per network interface, which only confuses).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostRoute {
    /// No currently selected path (including after close).
    Unknown,
    /// Straight to the computer, at this address: the far end of the TCP connection.
    Direct(String),
    /// Through the relay with this host name; the computer's own address stays unknown.
    Relay(String),
}

impl HostMachine {
    /// The name kept as sent, but trimmed and cut at [`MAX_NAME_CHARS`]: display data
    /// does not fail a handshake.
    pub(crate) fn reported(name: &str, route: HostRoute) -> Self {
        let name = name.trim().chars().take(MAX_NAME_CHARS).collect::<String>();
        Self {
            name: name.trim_end().to_owned(),
            route,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_name_as_reported_and_the_route_taken() {
        let machine = HostMachine::reported(" build-01 ", HostRoute::Direct("192.168.1.5".into()));
        assert_eq!(
            machine,
            HostMachine {
                name: "build-01".into(),
                route: HostRoute::Direct("192.168.1.5".into()),
            }
        );
    }

    #[test]
    fn bounds_a_long_name() {
        let long = "名".repeat(MAX_NAME_CHARS + 10);
        let machine = HostMachine::reported(&long, HostRoute::Relay("relay.example.com".into()));
        assert_eq!(machine.name.chars().count(), MAX_NAME_CHARS);
    }
}
