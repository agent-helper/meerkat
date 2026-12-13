use std::cmp::Ordering;

/// `major.minor.patch`; build metadata (`+abc`) is ignored, pre-releases are rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HostVersion {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl HostVersion {
    pub fn parse(text: &str) -> Option<HostVersion> {
        let core = text.split_once('+').map_or(text, |(core, _)| core);
        let mut parts = core.split('.');
        let mut next = || {
            let part = parts.next()?;
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse::<u64>().ok()
        };
        let version = HostVersion {
            major: next()?,
            minor: next()?,
            patch: next()?,
        };
        parts.next().is_none().then_some(version)
    }
}

impl Ord for HostVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch))
    }
}

impl PartialOrd for HostVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for HostVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> HostVersion {
        HostVersion::parse(text).unwrap()
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(v("0.10.0") > v("0.9.9"));
        assert_eq!(v("1.2.3+abc"), v("1.2.3"));
        assert!(HostVersion::parse("1.2.3-rc1").is_none());
        assert!(HostVersion::parse("1.2").is_none());
        assert!(HostVersion::parse("1.2.3.4").is_none());
        assert!(HostVersion::parse("1.2.x").is_none());
        assert!(HostVersion::parse("").is_none());
        assert_eq!(v("1.2.3").to_string(), "1.2.3");
    }
}
