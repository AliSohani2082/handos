//! What a package may do outside the canvas. A capability is a name such as `input.pointer`, or a
//! family with a target such as `net:api.example.com`.

/// Every capability family, and whether it takes a target after a colon.
const FAMILIES: [(&str, bool); 15] = [
    ("input.pointer", false),
    ("input.keyboard", false),
    ("clipboard.read", false),
    ("clipboard.write", false),
    ("screen.capture", false),
    ("windows.read", false),
    ("windows.focus", false),
    ("audio.record", false),
    ("audio.play", false),
    ("control", false),
    ("net", true),
    ("provider", true),
    ("secret", true),
    ("fs.read", true),
    ("process.spawn", true),
];

fn split(capability: &str) -> (&str, Option<&str>) {
    match capability.split_once(':') {
        Some((family, target)) => (family, Some(target)),
        None => (capability, None),
    }
}

/// Whether `capability` is one handOs knows, as a manifest or an `allow` list would write it.
pub fn is_known(capability: &str) -> bool {
    let (family, target) = split(capability);
    FAMILIES.iter().any(|(name, targeted)| {
        *name == family && *targeted == target.is_some_and(|target| !target.is_empty())
    })
}

/// The capabilities granted to one package.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Grants {
    /// The user's own scripts: everything.
    everything: bool,
    allow: Vec<String>,
}

impl Grants {
    pub fn everything() -> Self {
        Self {
            everything: true,
            allow: Vec::new(),
        }
    }

    pub fn only<S: Into<String>>(allow: impl IntoIterator<Item = S>) -> Self {
        Self {
            everything: false,
            allow: allow.into_iter().map(Into::into).collect(),
        }
    }

    pub fn allows(&self, capability: &str) -> bool {
        self.everything || self.allow.iter().any(|grant| covers(grant, capability))
    }

    /// What both allow.
    pub fn intersection(&self, other: &Self) -> Self {
        if self.everything {
            return other.clone();
        }
        if other.everything {
            return self.clone();
        }
        let narrower = |of: &Self, than: &Self| -> Vec<String> {
            let allow = of.allow.iter().filter(|grant| than.allows(grant));
            allow.cloned().collect()
        };
        let mut allow = narrower(self, other);
        allow.extend(narrower(other, self));
        allow.sort();
        allow.dedup();
        Self::only(allow)
    }
}

/// `net:*` covers every host, `net:*.example.com` every host below that domain, and a path covers
/// what lies under it.
fn covers(grant: &str, capability: &str) -> bool {
    let ((family, granted), (wanted_family, wanted)) = (split(grant), split(capability));
    if family != wanted_family {
        return false;
    }
    match (granted, wanted) {
        (None, None) => true,
        (Some("*"), Some(_)) => true,
        (Some(granted), Some(wanted)) if family == "net" => {
            granted.eq_ignore_ascii_case(wanted)
                || granted.strip_prefix("*.").is_some_and(|domain| {
                    let (domain, wanted) = (domain.to_lowercase(), wanted.to_lowercase());
                    wanted
                        .strip_suffix(&domain)
                        .is_some_and(|rest| rest.ends_with('.') && rest.len() > 1)
                })
        }
        (Some(granted), Some(wanted)) if family.starts_with("fs.") => {
            std::path::Path::new(wanted).starts_with(granted)
        }
        (Some(granted), Some(wanted)) => granted == wanted,
        _ => false,
    }
}

/// Ceilings from `permissions:` in `handos.yaml`: families nobody gets, the user's own scripts
/// included.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ceilings(Vec<String>);

impl Ceilings {
    pub fn deny<S: Into<String>>(families: impl IntoIterator<Item = S>) -> Self {
        Self(families.into_iter().map(Into::into).collect())
    }

    pub fn allows(&self, capability: &str) -> bool {
        let (family, _) = split(capability);
        !self.0.iter().any(|denied| denied == family)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_cover_exactly_what_they_name() {
        let grants = Grants::only(["input.pointer", "net:api.example.com", "provider:stt"]);
        assert!(grants.allows("input.pointer"));
        assert!(!grants.allows("input.keyboard"));
        assert!(grants.allows("net:API.example.com"));
        assert!(!grants.allows("net:example.com"));
        assert!(!grants.allows("net:evil-api.example.com"));
        assert!(grants.allows("provider:stt"));
        assert!(!grants.allows("provider:llm"));
        assert!(Grants::everything().allows("process.spawn:rm"));
        assert!(!Grants::default().allows("input.pointer"));
    }

    #[test]
    fn a_wildcard_host_covers_subdomains_but_not_lookalikes() {
        let grants = Grants::only(["net:*.example.com"]);
        assert!(grants.allows("net:api.example.com"));
        assert!(grants.allows("net:a.b.example.com"));
        assert!(!grants.allows("net:example.com"));
        assert!(!grants.allows("net:badexample.com"));
        assert!(Grants::only(["net:*"]).allows("net:anything.org"));
    }

    #[test]
    fn an_intersection_allows_what_both_allow() {
        let one = Grants::only(["net:*.example.com", "fs.read:/srv", "audio.record"]);
        let other = Grants::only([
            "net:api.example.com",
            "net:other.org",
            "fs.read:/srv/pictures",
            "input.pointer",
        ]);
        let both = Grants::only(["fs.read:/srv/pictures", "net:api.example.com"]);
        assert_eq!(one.intersection(&other), both);
        assert_eq!(other.intersection(&one), both);
        assert_eq!(one.intersection(&Grants::everything()), one);
        assert_eq!(Grants::everything().intersection(&one), one);
        assert_eq!(one.intersection(&Grants::default()), Grants::default());
    }

    #[test]
    fn a_path_covers_what_lies_under_it() {
        let grants = Grants::only(["fs.read:/srv/pictures"]);
        assert!(grants.allows("fs.read:/srv/pictures/cat.png"));
        assert!(!grants.allows("fs.read:/srv/pictures-private/cat.png"));
    }

    #[test]
    fn ceilings_apply_to_whole_families() {
        let ceilings = Ceilings::deny(["process.spawn"]);
        assert!(!ceilings.allows("process.spawn:ls"));
        assert!(ceilings.allows("net:example.com"));
    }

    #[test]
    fn unknown_capabilities_are_recognised_as_such() {
        assert!(is_known("audio.record"));
        assert!(is_known("net:example.com"));
        assert!(!is_known("net"));
        assert!(!is_known("net:"));
        assert!(!is_known("input.pointer:left"));
        assert!(!is_known("camera"));
    }
}
