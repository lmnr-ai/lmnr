//! What a credential may do. Every `/v1` route, `/v1/cli` route and MCP tool names the one
//! scope it needs: routes in their handler's [`super::Auth`] type, tools in
//! `api::v1::mcp::tool_scope`. This file is the only list of scopes.

/// Declares [`Scope`], its wire names, and one marker type per scope in [`require`].
macro_rules! scopes {
    ($($variant:ident => $name:literal,)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Scope {
            $($variant,)+
        }

        impl Scope {
            pub const ALL: &'static [Scope] = &[$(Scope::$variant,)+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Scope::$variant => $name,)+
                }
            }
        }

        /// Scopes as types, so a handler declares what it needs in its signature:
        /// `auth: Auth<require::DatasetsWrite>`.
        pub mod require {
            $(
                // A scope no route needs yet is still part of the list.
                #[allow(dead_code)]
                pub struct $variant;
                impl super::RequiredScope for $variant {
                    const SCOPE: super::Scope = super::Scope::$variant;
                }
            )+
        }
    };
}

scopes! {
    TracesIngest => "traces:ingest",
    TracesRead => "traces:read",
    TracesAnnotate => "traces:annotate",
    EvalsRead => "evals:read",
    EvalsWrite => "evals:write",
    DatasetsRead => "datasets:read",
    DatasetsWrite => "datasets:write",
    SignalsRead => "signals:read",
    SignalsWrite => "signals:write",
    DashboardsRead => "dashboards:read",
    DashboardsWrite => "dashboards:write",
    AlertsRead => "alerts:read",
    AlertsWrite => "alerts:write",
    LlmProfilesRead => "llm_profiles:read",
    LlmProfilesWrite => "llm_profiles:write",
    AgentUse => "agent:use",
    ProjectsRead => "projects:read",
    PiiRead => "pii:read",
}

/// A scope as a type parameter of [`super::Auth`].
pub trait RequiredScope {
    const SCOPE: Scope;
}

impl Scope {
    /// The read scope a write scope implies.
    fn implied_read(self) -> Option<Scope> {
        match self {
            Scope::EvalsWrite => Some(Scope::EvalsRead),
            Scope::DatasetsWrite => Some(Scope::DatasetsRead),
            Scope::SignalsWrite => Some(Scope::SignalsRead),
            Scope::DashboardsWrite => Some(Scope::DashboardsRead),
            Scope::AlertsWrite => Some(Scope::AlertsRead),
            Scope::LlmProfilesWrite => Some(Scope::LlmProfilesRead),
            _ => None,
        }
    }

    fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// The scopes a credential holds. Holding a write scope holds its read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scopes(u32);

impl Scopes {
    pub fn all() -> Self {
        Self::of(Scope::ALL)
    }

    pub fn of(scopes: &[Scope]) -> Self {
        Self(scopes.iter().fold(0, |bits, scope| {
            bits | scope.bit() | scope.implied_read().map_or(0, Scope::bit)
        }))
    }

    pub fn contains(self, scope: Scope) -> bool {
        self.0 & scope.bit() != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_fit_the_set() {
        assert!(Scope::ALL.len() <= u32::BITS as usize);
        let mut names: Vec<&str> = Scope::ALL.iter().map(|scope| scope.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), Scope::ALL.len());
    }

    #[test]
    fn every_write_implies_its_read() {
        for scope in Scope::ALL {
            let Some(resource) = scope.as_str().strip_suffix(":write") else {
                assert_eq!(scope.implied_read(), None, "{}", scope.as_str());
                continue;
            };
            let read = scope.implied_read().expect(scope.as_str());
            assert_eq!(read.as_str(), format!("{resource}:read"));
            assert!(Scopes::of(&[*scope]).contains(read));
        }
    }

    #[test]
    fn read_does_not_imply_write() {
        let reads = Scopes::of(&[Scope::DatasetsRead]);
        assert!(reads.contains(Scope::DatasetsRead));
        assert!(!reads.contains(Scope::DatasetsWrite));
        assert!(!reads.contains(Scope::TracesIngest));
    }

    #[test]
    fn all_holds_every_scope() {
        assert!(
            Scope::ALL
                .iter()
                .all(|scope| Scopes::all().contains(*scope))
        );
    }
}
