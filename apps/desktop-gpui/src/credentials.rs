//! Settings → Credentials: the vault's saved logins, cards and addresses, the password managers beside
//! it, and the profile's API keys. `vault.*` answers with metadata only and never a stored secret; the
//! one secret that comes back is an API key asked for by name (`/api/env/reveal`).
use crate::wire::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, fmt};

pub const ENV_ROUTE: &str = "/api/env";
pub const REVEAL_ROUTE: &str = "/api/env/reveal";

/// A value that must not reach a log line, a panic message or a probe. Only serde, on its way to the
/// gateway, and `expose` read it.
#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("[hidden]")
    }
}

macro_rules! call {
    ($name:ident, $method:expr, $reply:ty, $verb:ident, {$($fields:tt)*}) => {
        #[derive(Debug, Serialize)]
        pub struct $name { $($fields)* }
        impl Method for $name {
            const NAME: &'static str = $method;
            const $verb: bool = true;
            type Reply = $reply;
        }
    };
    ($name:ident, $method:expr, $reply:ty, {$($fields:tt)*}) => {
        #[derive(Debug, Serialize)]
        pub struct $name { $($fields)* }
        impl Method for $name {
            const NAME: &'static str = $method;
            type Reply = $reply;
        }
    };
}

call!(ListItems, "vault.list", Items, {});
call!(ListSources, "vault.sources", Sources, {});
call!(AddItem, "vault.add", Value, {
    pub kind: Kind,
    pub label: String,
    pub origin: String,
    pub secret: BTreeMap<&'static str, Secret>,
});
call!(UpdateItem, "vault.update", Value, {
    pub id: String,
    pub label: String,
    pub origin: String,
    pub secret: BTreeMap<&'static str, Secret>,
});
call!(RemoveItem, "vault.remove", Value, { pub id: String });
call!(SetSource, "vault.source.set", Value, { pub name: String, pub enabled: bool });
call!(UnlockSource, "vault.unlock", Value, { pub name: String, pub password: Secret });
call!(LockSource, "vault.lock", Value, { pub name: String });
call!(ReadKeys, ENV_ROUTE, BTreeMap<String, KeyRow>, HTTP_GET, {});
call!(SetKey, ENV_ROUTE, Value, HTTP_PUT, { pub key: String, pub value: Secret });
call!(RemoveKey, ENV_ROUTE, Value, HTTP_DELETE, { pub key: String });
call!(RevealKey, REVEAL_ROUTE, Revealed, HTTP_POST, { pub key: String });

#[derive(Debug, Deserialize)]
pub struct Revealed {
    pub key: String,
    pub value: Secret,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Login,
    Payment,
    Address,
}

impl Kind {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Login, "Login"),
        (Self::Payment, "Card"),
        (Self::Address, "Address"),
    ];

    /// None for a kind this build doesn't know: it is listed, and can be deleted, but not edited.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "login" => Some(Self::Login),
            "payment" => Some(Self::Payment),
            "address" => Some(Self::Address),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentifierType {
    Email,
    Phone,
    Username,
}

impl IdentifierType {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Email, "Email"),
        (Self::Phone, "Phone"),
        (Self::Username, "Username"),
    ];

    pub fn parse(name: &str) -> Self {
        match name {
            "phone" => Self::Phone,
            "username" => Self::Username,
            _ => Self::Email,
        }
    }

    fn wire(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Phone => "phone",
            Self::Username => "username",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Items {
    pub items: Vec<Item>,
}

/// One saved item, as metadata.
#[derive(Clone, Debug, Deserialize)]
pub struct Item {
    pub id: String,
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub identifier: Option<String>,
    #[serde(default)]
    pub identifier_type: Option<String>,
    #[serde(default)]
    pub has_otp: Option<bool>,
    pub backend: String,
}

impl Item {
    /// Only the local vault can be written; a password manager's items are changed in that manager.
    pub fn local(&self) -> bool {
        self.backend == "local"
    }

    /// Identifier and site, without the site when the label already is it.
    pub fn line(&self) -> String {
        let site = self.origin.as_deref().filter(|origin| {
            let host = origin.split_once("://").map_or(*origin, |(_, host)| host);
            host != self.label
        });
        [self.identifier.as_deref(), site]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[derive(Debug, Deserialize)]
pub struct Sources {
    pub sources: Vec<Source>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Source {
    pub name: String,
    pub display_name: String,
    pub enabled: bool,
    pub needs_unlock: bool,
    pub unlocked: bool,
    pub installed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceState {
    Missing,
    Off,
    Locked,
    Unlocked,
}

impl Source {
    pub fn state(&self) -> SourceState {
        match (self.installed, self.enabled, self.unlocked) {
            (false, _, _) => SourceState::Missing,
            (_, false, _) => SourceState::Off,
            (_, _, false) => SourceState::Locked,
            _ => SourceState::Unlocked,
        }
    }
}

/// One `.env` row. The backend also sends a partial preview of the value; it is not read.
#[derive(Clone, Debug, Deserialize)]
pub struct KeyRow {
    #[serde(default)]
    pub is_set: bool,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub provider_label: Option<String>,
    /// A messaging platform's own key, set up with that platform.
    #[serde(default)]
    pub channel_managed: bool,
}

impl KeyRow {
    pub fn line(&self) -> &str {
        [&self.description, &self.provider_label]
            .into_iter()
            .flatten()
            .map(|text| text.trim())
            .find(|text| !text.is_empty())
            .unwrap_or_default()
    }
}

/// How many matches a search shows; a longer search narrows it.
pub const KEY_MATCHES: usize = 12;

/// The rows to show: those that are set, or with a query every match, set or not.
pub fn shown_keys<'a>(
    keys: &'a BTreeMap<String, KeyRow>,
    query: &str,
) -> Vec<(&'a String, &'a KeyRow)> {
    let query = query.trim().to_lowercase();
    let own = keys.iter().filter(|(_, row)| !row.channel_managed);
    if query.is_empty() {
        return own.filter(|(_, row)| row.is_set).collect();
    }
    let mut found: Vec<_> = own
        .filter(|(name, row)| {
            name.to_lowercase().contains(&query) || row.line().to_lowercase().contains(&query)
        })
        .collect();
    found.sort_by_key(|(name, row)| (!row.is_set, !name.to_lowercase().contains(&query)));
    found.truncate(KEY_MATCHES);
    found
}

/// The search text as a key of its own, when it is a whole variable name nothing lists.
pub fn custom_key(keys: &BTreeMap<String, KeyRow>, query: &str) -> Option<String> {
    let name = query.trim();
    let valid = name.len() > 2
        && name.contains('_')
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    (valid && !keys.contains_key(name)).then(|| name.to_owned())
}

/// One input of the item form; `name` is the vault's own field name.
#[derive(Debug, PartialEq, Eq)]
pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub masked: bool,
    pub required: bool,
}

const fn field(
    name: &'static str,
    label: &'static str,
    hint: &'static str,
    masked: bool,
    required: bool,
) -> Field {
    Field {
        name,
        label,
        hint,
        masked,
        required,
    }
}

pub const LABEL: &str = "label";
pub const ORIGIN: &str = "origin";
pub const IDENTIFIER: &str = "identifier";
pub const OTP: &str = "otp_secret";

/// What every kind has. An item is only ever filled on the site it was saved for.
pub const COMMON: [Field; 2] = [
    field(LABEL, "Label", "GitHub work account", false, true),
    field(ORIGIN, "Site", "https://github.com", false, true),
];
const LOGIN: [Field; 3] = [
    field(IDENTIFIER, "Identifier", "", false, true),
    field("password", "Password", "", true, true),
    field(
        OTP,
        "Authenticator key",
        "Setup key or otpauth:// link",
        true,
        false,
    ),
];
const PAYMENT: [Field; 6] = [
    field("card_number", "Card number", "", true, true),
    field("cardholder_name", "Name on card", "", false, false),
    field("exp_month", "Expiry month", "MM", false, true),
    field("exp_year", "Expiry year", "YYYY", false, true),
    field("cvc", "CVC", "", true, true),
    field("billing_postal_code", "Postal code", "", false, false),
];
const ADDRESS: [Field; 6] = [
    field("address_line1", "Address line 1", "", false, true),
    field("address_line2", "Address line 2", "", false, false),
    field("city", "City", "", false, true),
    field("state", "State or region", "", false, false),
    field("postal_code", "Postal code", "", false, true),
    field("country", "Country", "", false, true),
];

pub fn fields(kind: Kind) -> &'static [Field] {
    match kind {
        Kind::Login => &LOGIN,
        Kind::Payment => &PAYMENT,
        Kind::Address => &ADDRESS,
    }
}

/// What the form holds when Save is pressed.
pub struct Entry<'a> {
    pub kind: Kind,
    pub identifier_type: IdentifierType,
    /// An edit: a blank field keeps what is stored.
    pub editing: bool,
    pub remove_otp: bool,
    pub values: &'a [(&'static str, String)],
}

#[derive(Debug)]
pub struct Draft {
    pub label: String,
    pub origin: String,
    pub secret: BTreeMap<&'static str, Secret>,
}

impl Entry<'_> {
    fn value(&self, name: &str) -> &str {
        self.values
            .iter()
            .find(|(field, _)| *field == name)
            .map_or("", |(_, value)| value)
    }

    /// The write, or one sentence about what is missing. The sentence never quotes a value.
    pub fn draft(&self) -> Result<Draft, String> {
        let label = self.value(LABEL).trim();
        if label.is_empty() {
            return Err("Label is required.".into());
        }
        let typed = self.value(ORIGIN).trim();
        let host = typed.split('/').next().unwrap_or_default();
        let bare = !typed.contains("://") && host.contains('.') && !host.contains(['@', ' ']);
        let origin = if bare {
            format!("https://{typed}")
        } else {
            typed.to_owned()
        };
        let site = url::Url::parse(&origin).ok().filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
        });
        if site.is_none() {
            return Err("Site must be an address like https://example.com.".into());
        }
        let mut secret = BTreeMap::new();
        for field in fields(self.kind) {
            let typed = self.value(field.name);
            let value = match field.name {
                // A password may start or end with a space.
                "password" => typed.to_owned(),
                "card_number" => typed.chars().filter(|c| !c.is_whitespace()).collect(),
                _ => typed.trim().to_owned(),
            };
            if !value.is_empty() {
                secret.insert(field.name, Secret::new(value));
            } else if field.required && (!self.editing || field.name == IDENTIFIER) {
                return Err(format!("{} is required.", field.label));
            }
        }
        if self.kind == Kind::Login {
            secret.insert("identifier_type", Secret::new(self.identifier_type.wire()));
            if self.remove_otp {
                // Empty removes an optional field.
                secret.insert(OTP, Secret::default());
            }
        }
        Ok(Draft {
            label: label.to_owned(),
            origin,
            secret,
        })
    }
}

/// The API-key requests the transports carry over HTTP: these four shapes and nothing else, so no
/// caller can name another profile or route. None means the frame isn't one of them.
pub(crate) fn env_request(
    frame: &Value,
    params: &Map<String, Value>,
) -> Option<(reqwest::Method, &'static str)> {
    let route = |verb: &str, route: &str| frame.get(verb).and_then(Value::as_str) == Some(route);
    let only = |names: &[&str]| {
        params.len() == names.len()
            && names
                .iter()
                .all(|name| params.get(*name).is_some_and(Value::is_string))
    };
    if route("http_get", ENV_ROUTE) && only(&[]) {
        Some((reqwest::Method::GET, ENV_ROUTE))
    } else if route("http_put", ENV_ROUTE) && only(&["key", "value"]) {
        Some((reqwest::Method::PUT, ENV_ROUTE))
    } else if route("http_delete", ENV_ROUTE) && only(&["key"]) {
        Some((reqwest::Method::DELETE, ENV_ROUTE))
    } else if route("http_post", REVEAL_ROUTE) && only(&["key"]) {
        Some((reqwest::Method::POST, REVEAL_ROUTE))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry<'a>(kind: Kind, editing: bool, values: &'a [(&'static str, String)]) -> Entry<'a> {
        Entry {
            kind,
            identifier_type: IdentifierType::Email,
            editing,
            remove_otp: false,
            values,
        }
    }

    fn login(password: &str) -> Vec<(&'static str, String)> {
        vec![
            (LABEL, " Example ".into()),
            (ORIGIN, "https://example.test".into()),
            (IDENTIFIER, "someone@example.test".into()),
            ("password", password.into()),
        ]
    }

    #[test]
    fn a_secret_prints_nothing_and_still_reaches_the_wire() {
        let unlock = UnlockSource {
            name: "bitwarden".into(),
            password: Secret::new("fake-master"),
        };
        assert!(!format!("{unlock:?}").contains("fake-master"));
        assert_eq!(
            serde_json::to_value(&unlock).unwrap(),
            json!({"name": "bitwarden", "password": "fake-master"})
        );
        let values = login("fake-pass");
        let draft = entry(Kind::Login, false, &values).draft().unwrap();
        assert!(!format!("{draft:?}").contains("fake-pass"));
        let shown: Revealed =
            serde_json::from_value(json!({"key": "FAKE_KEY", "value": "fake-value"})).unwrap();
        assert!(!format!("{shown:?}").contains("fake-value"));
    }

    #[test]
    fn a_new_login_needs_its_password_and_keeps_its_spaces() {
        let draft = entry(Kind::Login, false, &login(" fake pass "))
            .draft()
            .unwrap();
        assert_eq!(draft.label, "Example");
        assert_eq!(draft.secret["password"].expose(), " fake pass ");
        assert_eq!(draft.secret["identifier_type"].expose(), "email");
        assert!(!draft.secret.contains_key(OTP));
        assert_eq!(
            entry(Kind::Login, false, &login("")).draft().unwrap_err(),
            "Password is required."
        );
    }

    #[test]
    fn a_blank_field_in_an_edit_is_left_out_so_the_stored_one_stays() {
        let values = login("");
        let mut edit = entry(Kind::Login, true, &values);
        let draft = edit.draft().unwrap();
        assert!(!draft.secret.contains_key("password") && !draft.secret.contains_key(OTP));
        edit.remove_otp = true;
        assert_eq!(edit.draft().unwrap().secret[OTP].expose(), "");
        let card = [
            (LABEL, "Card".into()),
            (ORIGIN, "https://shop.example.test".into()),
        ];
        assert!(
            entry(Kind::Payment, true, &card)
                .draft()
                .unwrap()
                .secret
                .is_empty()
        );
        assert!(entry(Kind::Payment, false, &card).draft().is_err());
    }

    #[test]
    fn a_site_must_be_a_plain_web_address_and_the_refusal_quotes_nothing() {
        for site in [
            "",
            "example",
            "ftp://example.test",
            "me:fake-pass@example.test",
            "https://me:fake-pass@example.test",
        ] {
            let mut values = login("fake-pass");
            values[1].1 = site.into();
            let refusal = entry(Kind::Login, false, &values).draft().unwrap_err();
            assert!(refusal.starts_with("Site") && !refusal.contains("fake-pass"));
        }
        let mut values = login("fake-pass");
        values[1].1 = "example.test/login".into();
        let draft = entry(Kind::Login, false, &values).draft().unwrap();
        assert_eq!(draft.origin, "https://example.test/login");
    }

    #[test]
    fn keys_show_what_is_set_and_a_search_reaches_the_rest() {
        let keys: BTreeMap<String, KeyRow> = serde_json::from_value(json!({
            "FAKE_SEARCH_KEY": {"is_set": true, "redacted_value": "«redacted:fake...tail»", "description": "Search"},
            "FAKE_IMAGE_KEY": {"is_set": false, "description": "Images", "provider_label": ""},
            "FAKE_CHANNEL_TOKEN": {"is_set": true, "channel_managed": true},
        }))
        .unwrap();
        let names = |query| -> Vec<&str> {
            shown_keys(&keys, query)
                .into_iter()
                .map(|(name, _)| name.as_str())
                .collect()
        };
        assert_eq!(names(""), ["FAKE_SEARCH_KEY"]);
        assert_eq!(names("fake"), ["FAKE_SEARCH_KEY", "FAKE_IMAGE_KEY"]);
        assert_eq!(names("images"), ["FAKE_IMAGE_KEY"]);
        assert!(!format!("{keys:?}").contains("tail"), "the preview is read");
        assert_eq!(custom_key(&keys, " MY_OWN_KEY "), Some("MY_OWN_KEY".into()));
        for query in ["FAKE_IMAGE_KEY", "my_key", "KEY", "1_KEY", "MY KEY_"] {
            assert_eq!(custom_key(&keys, query), None, "{query}");
        }
    }

    #[test]
    fn an_item_line_drops_a_site_the_label_already_names() {
        let mut item: Item = serde_json::from_value(json!({"id": "vault_1", "kind": "login",
            "label": "example.test", "origin": "https://example.test", "identifier": "me", "backend": "local"}))
        .unwrap();
        assert_eq!(item.line(), "me");
        item.label = "Work".into();
        assert_eq!(item.line(), "me · https://example.test");
    }

    #[test]
    fn only_the_four_key_requests_ride_http() {
        let ask = |frame: Value| {
            env_request(&frame, frame["params"].as_object().unwrap())
                .map(|(method, route)| (method.to_string(), route))
        };
        assert_eq!(
            ask(json!({"http_get": ENV_ROUTE, "params": {}})),
            Some(("GET".into(), ENV_ROUTE))
        );
        assert_eq!(
            ask(json!({"http_delete": ENV_ROUTE, "params": {"key": "FAKE_KEY"}})),
            Some(("DELETE".into(), ENV_ROUTE))
        );
        assert_eq!(
            ask(json!({"http_post": REVEAL_ROUTE, "params": {"key": "FAKE_KEY"}})),
            Some(("POST".into(), REVEAL_ROUTE))
        );
        for frame in [
            json!({"http_get": REVEAL_ROUTE, "params": {"key": "FAKE_KEY"}}),
            json!({"http_get": ENV_ROUTE, "params": {"profile": "other"}}),
            json!({"http_put": ENV_ROUTE, "params": {"key": "FAKE_KEY", "value": "x", "profile": "other"}}),
            json!({"http_put": ENV_ROUTE, "params": {"key": "FAKE_KEY", "value": 1}}),
            json!({"http_delete": "/api/sessions", "params": {"key": "FAKE_KEY"}}),
        ] {
            assert_eq!(ask(frame.clone()), None, "{frame}");
        }
    }
}
