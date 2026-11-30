//! What looks like a key in what an agent sends through a pipe: a private
//! key's armor (PEM's, PGP's, PuTTY's) or the shape of a service's key, as
//! secret scanners such as gitleaks know them. Not the vault's values,
//! which `agents::secrets_in` finds: a key the agent copied from a file or a
//! page, which no vault holds. A shape can be wrong, so what has one waits
//! for the person rather than being refused.

use std::sync::LazyLock;

use regex::bytes::Regex;

static SHAPES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?-u)-----BEGIN[ A-Z0-9]*PRIVATE KEY( BLOCK)?-----",
        r"|PuTTY-User-Key-File-[0-9]",
        r"|\b(?:AKIA|ASIA|ABIA|ACCA)[0-9A-Z]{16}\b",
        r"|\bgh[pousr]_[0-9A-Za-z]{36}\b",
        r"|\bgithub_pat_[0-9A-Za-z_]{82}\b",
        r"|\bglpat-[0-9A-Za-z_-]{20}\b",
        r"|\bxox[abposr]-[0-9A-Za-z-]{10,}",
        r"|\bxapp-[0-9]-[A-Z0-9]+-[0-9]+-[a-z0-9]+",
        r"|\b[sr]k_(?:live|test|prod)_[0-9A-Za-z]{10,99}\b",
        r"|\bsk-ant-[0-9A-Za-z_-]{80,}",
        r"|\bsk-(?:proj|svcacct|admin)-[0-9A-Za-z_-]{40,}",
        r"|\bsk-[0-9A-Za-z]{20}T3BlbkFJ[0-9A-Za-z]{20}\b",
        r"|\bAIza[0-9A-Za-z_-]{35}\b",
        r"|\bSG\.[0-9A-Za-z_-]{22}\.[0-9A-Za-z_-]{43}\b",
        r"|\bnpm_[0-9A-Za-z]{36}\b",
        r"|\bhf_[A-Za-z]{34}\b",
        r"|\bpypi-AgEIcHlwaS5vcmc[0-9A-Za-z_-]{50,}",
        r"|\bdop_v1_[a-f0-9]{64}\b",
        r"|\bshp(?:at|ca|pa|ss)_[a-fA-F0-9]{32}\b",
    ))
    .expect("the shapes are a valid pattern")
});

static ARMOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u)-----BEGIN[ A-Z0-9]*PRIVATE KEY( BLOCK)?-----|PuTTY-User-Key-File-[0-9]").expect("armor is a valid pattern")
});

/// Whether `bytes` hold a private key's armor (PEM's, PGP's, PuTTY's),
/// which only a private key has, whatever the file is called.
pub(crate) fn private_key(bytes: &[u8]) -> bool {
    ARMOR.is_match(bytes)
}

/// Where in a message something looks like a key: in its text, and in
/// which of its files (by index).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Found {
    pub text: bool,
    pub files: Vec<usize>,
}

impl Found {
    pub(crate) fn any(&self) -> bool {
        self.text || !self.files.is_empty()
    }
}

pub(crate) fn find(text: &str, files: &[Vec<u8>]) -> Found {
    Found {
        text: SHAPES.is_match(text.as_bytes()),
        files: files.iter().enumerate().filter(|(_, bytes)| SHAPES.is_match(bytes)).map(|(index, _)| index).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value of `prefix` and `length` more of `fill`, made here so no
    /// key-shaped text sits in the source for a secret scanner to find.
    fn shaped(prefix: &str, fill: char, length: usize) -> String {
        format!("{prefix}{}", fill.to_string().repeat(length))
    }

    #[test]
    fn a_private_keys_armor_and_service_keys_look_like_keys() {
        let armor = ["-----BEGIN ", "OPENSSH PRIVATE KEY", "-----\nb3Blbn\n"].concat();
        let pgp = ["-----BEGIN PGP ", "PRIVATE KEY BLOCK", "-----"].concat();
        let putty = ["PuTTY-User-Key-", "File-3: ssh-ed25519"].concat();
        for text in [
            armor,
            pgp,
            putty,
            shaped("AKIA", 'Q', 16),
            shaped("ghp_", 'a', 36),
            shaped("sk_li", 'x', 0) + &shaped("ve_", '4', 30),
            shaped("AIza", 'B', 35),
            shaped("glpat-", 'z', 20),
        ] {
            let message = format!("Here: {text} as asked.");
            assert!(find(&message, &[]).text, "{text}");
            assert_eq!(find("", &[message.into_bytes()]).files, [0]);
        }
    }

    #[test]
    fn everyday_text_and_a_public_key_dont() {
        let public = ["-----BEGIN ", "PUBLIC KEY", "-----"].concat();
        for text in [
            "The launch is Friday; the key decision is the price.".to_owned(),
            public,
            shaped("AKIA", 'Q', 10),
            shaped("ghp_", 'a', 20),
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5 matt@laptop".to_owned(),
        ] {
            assert!(!find(&text, &[text.clone().into_bytes()]).any(), "{text}");
        }
    }
}
