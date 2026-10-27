use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentityProvider {
    Basic,
    Tinyauth,
    Authelia,
    Authentik,
    PocketId,
    Custom,
}

impl IdentityProvider {
    pub fn id(self) -> &'static str {
        match self {
            Self::Basic => "basic",
            Self::Tinyauth => "tinyauth",
            Self::Authelia => "authelia",
            Self::Authentik => "authentik",
            Self::PocketId => "pocket_id",
            Self::Custom => "custom",
        }
    }
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Basic => "HTTP Basic Auth",
            Self::Tinyauth => "Tinyauth",
            Self::Authelia => "Authelia",
            Self::Authentik => "authentik",
            Self::PocketId => "Pocket ID",
            Self::Custom => "OIDC",
        }
    }
    pub fn supports(self, method: IntegrationMethod) -> bool {
        match self {
            Self::Basic => method == IntegrationMethod::Basic,
            Self::Tinyauth | Self::Authelia | Self::Authentik => method != IntegrationMethod::Basic,
            Self::PocketId | Self::Custom => method == IntegrationMethod::Oidc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationMethod {
    Basic,
    ForwardAuth,
    Oidc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub provider: IdentityProvider,
    pub method: IntegrationMethod,
}
impl Choice {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.provider.supports(self.method),
            "unsupported authentication provider and integration method combination"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_methods_are_explicit_and_reject_invalid_pairs() {
        for provider in [
            IdentityProvider::Tinyauth,
            IdentityProvider::Authelia,
            IdentityProvider::Authentik,
        ] {
            assert!(provider.supports(IntegrationMethod::ForwardAuth));
            assert!(provider.supports(IntegrationMethod::Oidc));
        }
        for provider in [IdentityProvider::PocketId, IdentityProvider::Custom] {
            assert!(!provider.supports(IntegrationMethod::ForwardAuth));
            assert!(provider.supports(IntegrationMethod::Oidc));
        }
        assert!(IdentityProvider::Basic.supports(IntegrationMethod::Basic));
        assert!(!IdentityProvider::Basic.supports(IntegrationMethod::Oidc));
        assert!(!IdentityProvider::Authelia.supports(IntegrationMethod::Basic));
    }

    #[test]
    fn selection_serializes_as_independent_provider_and_method() {
        let selection = Choice {
            provider: IdentityProvider::Authelia,
            method: IntegrationMethod::Oidc,
        };
        let json = serde_json::to_value(selection).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"provider":"authelia","method":"oidc"})
        );
        assert_eq!(serde_json::from_value::<Choice>(json).unwrap(), selection);
        assert!(serde_json::from_value::<Choice>(
            serde_json::json!({"provider":"pocket_id","method":"forward_auth"})
        )
        .unwrap()
        .validate()
        .is_err());
        assert!(serde_json::from_value::<Choice>(
            serde_json::json!({"provider":"unknown","method":"oidc"})
        )
        .is_err());
    }
}
