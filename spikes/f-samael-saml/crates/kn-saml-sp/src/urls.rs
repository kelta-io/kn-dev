//! Today's URL shapes (Spring Security SAML2 defaults used by kelta-auth).

#[derive(Clone)]
pub struct SpUrls {
    pub base: String,
}

impl SpUrls {
    /// Entity id: `{baseUrl}/saml2/service-provider-metadata/{registrationId}`.
    pub fn entity_id(&self, reg: &str) -> String {
        format!("{}/saml2/service-provider-metadata/{reg}", self.base)
    }
    pub fn metadata(&self, reg: &str) -> String {
        format!("{}/saml2/metadata/{reg}", self.base)
    }
    /// ACS: `{baseUrl}/login/saml2/sso/{registrationId}`.
    pub fn acs(&self, reg: &str) -> String {
        format!("{}/login/saml2/sso/{reg}", self.base)
    }
    /// SLO: `{baseUrl}/logout/saml2/slo/{registrationId}`.
    pub fn slo(&self, reg: &str) -> String {
        format!("{}/logout/saml2/slo/{reg}", self.base)
    }
}
