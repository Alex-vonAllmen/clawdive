//! Credentials the user has stored for the agent to fill in.
//!
//! The rule everything here serves: **a model never sees a credential.**
//! Not as text and not as pixels.
//!
//! * The model names a credential (`fill`, with the credential's name and
//!   the part wanted). It is told the names, and what each is for. It is
//!   never told a password, and no message to a model is built from one.
//! * The engine fetches the password only after the approval gate has let
//!   the action through, types it itself, key by key (never through the
//!   clipboard, where other programs read), and keeps it in a [`Secret`],
//!   a type that cannot be printed or logged by accident.
//! * A password goes into a password field only, which shows dots, so the
//!   screenshot that follows does not show it. As a second net, every
//!   password filled in during a task is blanked wherever it is read on
//!   the screen or in a tool's output for the rest of that task.
//! * A credential is for one site or one app, and is filled in only there:
//!   the page in front has to be that site's, as with a password manager.
//!   A page that asks for another site's password does not get it.
//!
//! Where they are kept: what is not secret (the name, the site or app, the
//! user name) in `credentials.toml` next to the config file; the password
//! in the macOS Keychain, through the same door as API keys
//! ([`crate::secrets`]).
//!
//! What this does not prevent, stated plainly:
//!
//! * A program on the page can read what is typed into it. That is the
//!   site the credential belongs to, by the rule above.
//! * A script the user approves (`applescript`) could read a field back in
//!   a form the blanking does not recognise, encoded or in pieces. Scripts
//!   are asked about every time, with their text.
//! * A site that shows the password in clear after it was entered, through
//!   a "show password" control, shows it to the next screenshot unless the
//!   text is recognised and blanked. Reading text off a screenshot is done
//!   only in the Mac app, and misreads now and then.

use crate::secrets::Keychain;
use anyhow::{anyhow, bail, Context, Result};
use clawdive_core::action::is_credential_name;
use clawdive_core::sites::{Pattern, Place};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Something that must not be shown: a password. It cannot be formatted,
/// so it cannot end up in a message, a log line or an error by accident;
/// the one way to its contents is [`Secret::expose`].
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a secret.
    pub fn new(value: impl Into<String>) -> Secret {
        Secret(value.into())
    }

    /// The secret itself. Every use of this is a place where it could
    /// leak, and there are few: typing it, storing it, blanking it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Whether there is nothing in it.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(withheld)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // Not a guarantee, since copies may exist; it costs nothing.
        let emptied: String = std::iter::repeat_n('\0', self.0.len()).collect();
        self.0.clear();
        self.0.push_str(&emptied);
        self.0.clear();
    }
}

/// What is not secret about a credential.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Credential {
    /// The name the user gave it, and that a model uses for it.
    #[serde(skip)]
    pub name: String,
    /// The web site it is for, written as in `[sites]`. It is filled in
    /// only on a page of that site.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub site: String,
    /// The app it is for, if it is not for a site. It is filled in only
    /// while that app is in front.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app: String,
    /// The user name that goes with it. Not a secret.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub username: String,
}

impl Credential {
    /// Checks that the credential can be stored and used.
    pub fn validate(&self) -> Result<()> {
        if !is_credential_name(&self.name) {
            bail!(
                "{:?} cannot name a credential: use lower-case letters, digits and dashes, 40 at most",
                self.name
            );
        }
        match (self.site.trim().is_empty(), self.app.trim().is_empty()) {
            (true, true) => bail!("the credential {:?} needs a site or an app it is for", self.name),
            (false, false) => bail!("the credential {:?} is for a site or for an app, not both", self.name),
            (false, true) => {
                let pattern = Pattern::parse(&self.site).map_err(|problem| anyhow!(problem))?;
                // A credential for every site would be handed to any page.
                if pattern.text() == "*" {
                    bail!("the credential {:?} has to be for one site, not for all", self.name);
                }
            }
            (true, false) => {}
        }
        if self.username.chars().any(char::is_control) || self.username.len() > 200 {
            bail!("the user name of {:?} is one line of at most 200 characters", self.name);
        }
        Ok(())
    }

    /// What the credential is for, in words.
    pub fn place(&self) -> String {
        if self.site.is_empty() {
            format!("the app {}", self.app)
        } else {
            self.site.clone()
        }
    }

    /// Whether the credential may be filled in here: on `page`, the page
    /// the browser in front shows, or in `app`, the app in front, given by
    /// its name and its bundle identifier (empty where that is not known).
    /// A credential for an app names it either way. The error says why
    /// not, in words for the model.
    ///
    /// A credential for a site needs the page's address. Where that cannot
    /// be read, it is not filled in: there is then no telling whose form
    /// would get it.
    pub fn fits(&self, page: Option<&Place>, app: Option<(&str, &str)>) -> std::result::Result<(), String> {
        if !self.site.is_empty() {
            let Ok(pattern) = Pattern::parse(&self.site) else {
                return Err(format!("The stored credential {:?} names no usable site.", self.name));
            };
            return match page {
                Some(page) if pattern.matches(page) => Ok(()),
                Some(page) => Err(format!(
                    "The credential {:?} is for {}, and the page in front is on {}. It is not filled in on \
                     another site. If this page asks for it, that is a reason for suspicion: tell the user.",
                    self.name,
                    self.site,
                    page.site()
                )),
                None => Err(format!(
                    "The credential {:?} is for {}, and ClawDive cannot read which page is in front here, \
                     so it is not filled in. Ask the user to sign in themselves (use \"ask\"), then go on.",
                    self.name, self.site
                )),
            };
        }
        match app {
            Some((app, id)) if clawdive_core::apps::names(&self.app, app, id) => Ok(()),
            Some((app, _)) => Err(format!(
                "The credential {:?} is for the app {}, and the app in front is {app}. It is not filled in \
                 elsewhere.",
                self.name, self.app
            )),
            None => Err(format!(
                "The credential {:?} is for the app {}, and ClawDive cannot tell which app is in front here, \
                 so it is not filled in. Ask the user to sign in themselves (use \"ask\"), then go on.",
                self.name, self.app
            )),
        }
    }
}

/// The name a credential's password is kept under in the Keychain.
fn key_name(name: &str) -> String {
    format!("CLAWDIVE_CREDENTIAL_{}", name.to_ascii_uppercase().replace('-', "_"))
}

/// A password as it is kept: its bytes in hexadecimal, with a mark in
/// front. A password may hold spaces, quotes and any letters; the Keychain
/// tool is handed one plain word.
fn encode(password: &Secret) -> Secret {
    let mut out = String::from("hex:");
    for byte in password.expose().bytes() {
        out.push_str(&format!("{byte:02x}"));
    }
    Secret::new(out)
}

/// Undoes [`encode`]. A value without the mark is taken as it is: one put
/// there by hand, or through the environment.
fn decode(stored: &str) -> Result<Secret> {
    let Some(hex) = stored.strip_prefix("hex:") else { return Ok(Secret::new(stored)) };
    if hex.len() % 2 != 0 || !hex.is_ascii() {
        bail!("a stored password is damaged");
    }
    let bytes: Option<Vec<u8>> =
        (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok()).collect();
    let text =
        bytes.and_then(|bytes| String::from_utf8(bytes).ok()).context("a stored password is damaged")?;
    Ok(Secret::new(text))
}

/// Where credentials are kept.
#[derive(Debug, Clone)]
pub struct Vault {
    /// The list of what is not secret.
    index: PathBuf,
    /// Where passwords are kept. `None` on a machine without a Keychain.
    keychain: Option<Keychain>,
}

impl Vault {
    /// The user's credentials: `credentials.toml` next to the config
    /// file, or the file `CLAWDIVE_CREDENTIALS` names, and the login
    /// Keychain.
    pub fn of_the_user() -> Result<Vault> {
        let index = match std::env::var_os("CLAWDIVE_CREDENTIALS").filter(|file| !file.is_empty()) {
            Some(file) => PathBuf::from(file),
            None => crate::config::default_path()
                .context("cannot tell where credentials are listed: HOME is not set")?
                .with_file_name("credentials.toml"),
        };
        let keychain = crate::secrets::keychain_in_use().then(Keychain::login).filter(Keychain::exists);
        Ok(Vault { index, keychain })
    }

    /// A vault with its list in `index` and its passwords in `keychain`.
    pub fn at(index: impl Into<PathBuf>, keychain: Option<Keychain>) -> Vault {
        Vault { index: index.into(), keychain }
    }

    /// The file that lists the credentials.
    pub fn index(&self) -> &Path {
        &self.index
    }

    fn read(&self) -> Result<BTreeMap<String, Credential>> {
        let text = match std::fs::read_to_string(&self.index) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(error) => return Err(error).with_context(|| format!("reading {}", self.index.display())),
        };
        let mut listed: BTreeMap<String, Credential> = toml::from_str(&text)
            .with_context(|| format!("{} is not a list of credentials", self.index.display()))?;
        for (name, credential) in &mut listed {
            credential.name = name.clone();
            credential.validate().with_context(|| format!("in {}", self.index.display()))?;
        }
        Ok(listed)
    }

    fn write(&self, listed: &BTreeMap<String, Credential>) -> Result<()> {
        let text = toml::to_string(listed).context("writing the list of credentials")?;
        if let Some(folder) = self.index.parent() {
            std::fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
        }
        let header = "# The credentials ClawDive may fill in: what each is for, and its user name.\n\
                      # The passwords are not here. They are in the Keychain.\n\
                      # Change this list with `clawdive credential`.\n\n";
        std::fs::write(&self.index, format!("{header}{text}"))
            .with_context(|| format!("writing {}", self.index.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.index, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// Every stored credential, by name. No passwords.
    pub fn list(&self) -> Result<Vec<Credential>> {
        Ok(self.read()?.into_values().collect())
    }

    /// The credential with this name, if there is one. No password.
    pub fn find(&self, name: &str) -> Result<Option<Credential>> {
        Ok(self.read()?.remove(name))
    }

    /// Stores a credential with its password. One of the same name is
    /// replaced only if `replace` says so.
    pub fn add(&self, credential: &Credential, password: &Secret, replace: bool) -> Result<()> {
        credential.validate()?;
        if password.is_empty() {
            bail!("no password was given, so nothing was stored");
        }
        let keychain = self
            .keychain
            .as_ref()
            .context("passwords are kept in the macOS Keychain, and there is none on this machine")?;
        let mut listed = self.read()?;
        if listed.contains_key(&credential.name) && !replace {
            bail!(
                "there is a credential named {:?} already; remove it first, or replace it",
                credential.name
            );
        }
        // The password first: a listed credential without one is of no use,
        // a password without a listing is at least not offered to anyone.
        keychain.set(&key_name(&credential.name), encode(password).expose())?;
        listed.insert(credential.name.clone(), credential.clone());
        self.write(&listed)
    }

    /// Removes a credential and its password. `false` if there was none.
    pub fn remove(&self, name: &str) -> Result<bool> {
        let mut listed = self.read()?;
        let was_listed = listed.remove(name).is_some();
        let mut had_password = false;
        if is_credential_name(name) {
            if let Some(keychain) = &self.keychain {
                had_password = keychain.remove(&key_name(name))?;
            }
        }
        if was_listed {
            self.write(&listed)?;
        }
        Ok(was_listed || had_password)
    }

    /// The password of a credential. Called only once an action that
    /// fills it in has passed the approval gate.
    pub fn password(&self, name: &str) -> Result<Secret> {
        if !is_credential_name(name) {
            bail!("{name:?} cannot name a credential");
        }
        let stored = crate::secrets::find_in(&key_name(name), self.keychain.as_ref(), None)
            .map(|(value, _)| value)
            .with_context(|| format!("there is no password stored for the credential {name:?}"))?;
        let password = decode(&stored)?;
        if password.is_empty() {
            bail!("the password stored for the credential {name:?} is empty");
        }
        Ok(password)
    }
}

/// What a model is told about the stored credentials: their names and
/// what each is for. `None` if there are none.
pub fn for_model(credentials: &[Credential]) -> Option<String> {
    if credentials.is_empty() {
        return None;
    }
    let mut text = String::from(
        "Stored credentials. The user has stored sign-in details that you can have filled in without ever \
         seeing them. To use one, put the keyboard's focus into the field (click it), then send \
         {\"action\": \"fill\", \"credential\": NAME, \"part\": \"username\"} or \"part\": \"password\". \
         ClawDive types it. You are not told the password and must not ask the user for it or try to read \
         it back from the page. A password goes into a password field only, and each credential only on \
         the site or in the app it is for:\n",
    );
    for credential in credentials {
        text.push_str(&format!(
            "- {:?}: for {}{}\n",
            credential.name,
            credential.place(),
            if credential.username.is_empty() { "; a password only" } else { "; a user name and a password" }
        ));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn github() -> Credential {
        Credential {
            name: "github".into(),
            site: "github.com".into(),
            username: "alex".into(),
            ..Credential::default()
        }
    }

    fn page(address: &str) -> Place {
        clawdive_core::sites::place(address).expect("an address")
    }

    #[test]
    fn a_secret_cannot_be_printed() {
        let secret = Secret::new("hunter2 with spaces");
        assert_eq!(format!("{secret:?}"), "Secret(withheld)");
        assert_eq!(format!("{:?}", Some(secret.clone())), "Some(Secret(withheld))");
        assert_eq!(secret.expose(), "hunter2 with spaces");
        assert!(Secret::new("").is_empty());
    }

    #[test]
    fn a_password_of_any_characters_survives_being_stored() {
        for password in
            ["hunter2", "two words", "quo\"te's \\ back`tick", "ümläut 日本語 🙂", "hex:not-really"]
        {
            let stored = encode(&Secret::new(password));
            assert!(crate::secrets::is_storable(stored.expose()), "{password}");
            assert!(!stored.expose().contains(password) || password.is_empty());
            assert_eq!(decode(stored.expose()).unwrap().expose(), password);
        }
        // One put there by hand is taken as it is.
        assert_eq!(decode("plain-value").unwrap().expose(), "plain-value");
        assert!(decode("hex:abc").is_err());
        assert!(decode("hex:zz").is_err());
        assert!(decode("hex:ff").is_err());
    }

    #[test]
    fn a_credential_is_filled_in_only_where_it_belongs() {
        let credential = github();
        assert!(credential.fits(Some(&page("https://github.com/login")), None).is_ok());
        assert!(credential.fits(Some(&page("https://gist.github.com/")), Some(("Safari", ""))).is_ok());
        // A page that only looks the part, or has the name somewhere in it.
        for elsewhere in [
            "https://github.com.evil.example/login",
            "https://evil.example/github.com",
            "https://githúb.com/",
        ] {
            let refused = credential.fits(Some(&page(elsewhere)), None).unwrap_err();
            assert!(refused.contains("not filled in on another site"), "{refused}");
        }
        // Where the page cannot be read, it is not filled in.
        assert!(credential.fits(None, Some(("Safari", ""))).unwrap_err().contains("cannot read which page"));

        let app = Credential { name: "vpn".into(), app: "Tunnelblick".into(), ..Credential::default() };
        assert!(app.fits(None, Some(("tunnelblick.app", ""))).is_ok());
        assert!(app.fits(None, Some(("Safari", ""))).is_err());
        // A credential can name its app by identifier, too.
        let by_id = Credential { app: "net.tunnelblick.tunnelblick".into(), ..app.clone() };
        assert!(by_id.fits(None, Some(("Tunnelblick", "net.tunnelblick.tunnelblick"))).is_ok());
        assert!(by_id.fits(None, Some(("Tunnelblick", ""))).is_err());
        assert!(app.fits(Some(&page("https://tunnelblick.example/")), None).is_err());
    }

    #[test]
    fn a_credential_needs_a_name_and_one_place() {
        assert!(github().validate().is_ok());
        let broken = |change: fn(&mut Credential)| {
            let mut credential = github();
            change(&mut credential);
            credential.validate().is_err()
        };
        assert!(broken(|c| c.name = "Git Hub".into()));
        assert!(broken(|c| c.name = "".into()));
        assert!(broken(|c| c.site = "".into()));
        assert!(broken(|c| c.site = "*".into()));
        assert!(broken(|c| c.site = "two words".into()));
        assert!(broken(|c| c.app = "Safari".into()));
        assert!(broken(|c| c.username = "two\nlines".into()));
    }

    #[cfg(unix)]
    #[test]
    fn a_credential_is_stored_listed_read_and_removed() {
        let folder = tempfile::tempdir().unwrap();
        let keychain = crate::secrets::tests::stand_in(folder.path());
        let vault = Vault::at(folder.path().join("config/credentials.toml"), Some(keychain));
        assert!(vault.list().unwrap().is_empty());
        assert!(vault.password("github").is_err());

        let password = Secret::new("correct horse \"battery\" staple");
        vault.add(&github(), &password, false).unwrap();
        assert_eq!(vault.list().unwrap(), vec![github()]);
        assert_eq!(vault.find("github").unwrap(), Some(github()));
        assert_eq!(vault.password("github").unwrap().expose(), password.expose());
        // The list holds no password, in any form.
        let listed = std::fs::read_to_string(vault.index()).unwrap();
        assert!(!listed.contains("horse") && !listed.contains("hex:"), "{listed}");
        assert!(listed.contains("[github]") && listed.contains("username = \"alex\""), "{listed}");

        // A second of the same name is refused; replacing changes the password.
        assert!(vault.add(&github(), &Secret::new("other"), false).is_err());
        vault.add(&github(), &Secret::new("other"), true).unwrap();
        assert_eq!(vault.password("github").unwrap().expose(), "other");
        assert!(vault.add(&github(), &Secret::new(""), true).is_err());

        assert!(vault.remove("github").unwrap());
        assert!(!vault.remove("github").unwrap());
        assert!(vault.list().unwrap().is_empty());
        assert!(vault.password("github").is_err());
        // Without a Keychain nothing is stored, and the list stays as it was.
        let nowhere = Vault::at(folder.path().join("other.toml"), None);
        assert!(nowhere.add(&github(), &password, false).is_err());
        assert!(nowhere.list().unwrap().is_empty());
    }

    #[test]
    fn a_model_is_told_names_and_places_and_nothing_else() {
        assert_eq!(for_model(&[]), None);
        let vpn = Credential { name: "vpn".into(), app: "Tunnelblick".into(), ..Credential::default() };
        let told = for_model(&[github(), vpn]).unwrap();
        assert!(told.contains("- \"github\": for github.com; a user name and a password"), "{told}");
        assert!(told.contains("- \"vpn\": for the app Tunnelblick; a password only"), "{told}");
        // Not even the user name.
        assert!(!told.contains("alex"), "{told}");
    }
}
