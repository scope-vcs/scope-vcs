use std::cmp::Ordering;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GoVersion<'v> {
    release: [u64; 3],
    prerelease: Option<&'v str>,
}

impl<'v> GoVersion<'v> {
    pub(crate) fn parse(version: &'v str) -> Option<Self> {
        let version = version.strip_prefix('v')?;
        let version = version.split_once('+').map_or(version, |(core, _)| core);
        let (core, prerelease) = match version.split_once('-') {
            Some((core, prerelease)) if !prerelease.is_empty() => (core, Some(prerelease)),
            Some(_) => return None,
            None => (version, None),
        };
        let mut parts = core.split('.');
        let mut release = [0; 3];
        for (index, slot) in release.iter_mut().enumerate() {
            match parts.next() {
                Some(part) if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) => {
                    *slot = part.parse().ok()?;
                }
                None if index > 0 => {}
                _ => return None,
            }
        }
        parts.next().is_none().then_some(Self {
            release,
            prerelease,
        })
    }
}

impl Ord for GoVersion<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.release
            .cmp(&other.release)
            .then_with(|| match (self.prerelease, other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(left), Some(right)) => left
                    .split('.')
                    .map(Identifier::of)
                    .cmp(right.split('.').map(Identifier::of)),
            })
    }
}

impl PartialOrd for GoVersion<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Identifier<'v> {
    Numeric(usize, &'v str),
    Text(&'v str),
}

impl<'v> Identifier<'v> {
    fn of(identifier: &'v str) -> Self {
        if !identifier.is_empty() && identifier.bytes().all(|b| b.is_ascii_digit()) {
            let digits = identifier.trim_start_matches('0');
            Self::Numeric(digits.len(), digits)
        } else {
            Self::Text(identifier)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::GoVersion;

    #[test]
    fn go_versions_order_by_release_then_prerelease() {
        let ordered = [
            "v0.9.9",
            "v1.0.0-0.20200101000000-abcdef123456",
            "v1.0.0-alpha",
            "v1.0.0-alpha.2",
            "v1.0.0-alpha.10",
            "v1.0.0-beta",
            "v1.0.0",
            "v1.0.1",
            "v1.1.0",
            "v2.0.0+incompatible",
            "v10.0.0",
        ];
        let parsed = ordered
            .iter()
            .map(|version| GoVersion::parse(version).expect(version))
            .collect::<Vec<_>>();

        assert!(
            parsed.windows(2).all(|pair| pair[0] < pair[1]),
            "{parsed:?}"
        );
        assert_eq!(GoVersion::parse("v1.0.0+meta"), GoVersion::parse("v1.0.0"));
        assert!(GoVersion::parse("1.0.0").is_none());
        assert!(GoVersion::parse("v1.x.0").is_none());
        assert!(GoVersion::parse("v1.0.0.0").is_none());
    }
}
