//! `claktory-account`: Claktory's account service, as one binary.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use claktory_account::protocol::normalize_email;
use claktory_account::server::{self, Config, Mailer, Secrets, Service, mail};

const USAGE: &str = "\
claktory-account: Claktory's account service

Usage:
  claktory-account [serve] --db FILE --secrets FILE [options]
  claktory-account init-secrets FILE
  claktory-account rotate-secrets FILE [--signing-key] [--k-share]
  claktory-account service-key-statement --secrets FILE [--service URL]
  claktory-account service-key-statement --secrets FILE --text FILE --signature ID:SIG --out FILE
  claktory-account check-statement URL
  claktory-account stats --db FILE [--format text|charts-json]
  claktory-account ai-reports --db FILE [--after ID] [--most N] [--format text|json]
  claktory-account backup --db FILE --to DIR [--keep N]
  claktory-account set-cloudflare-token FILE (the token on standard input)
  claktory-account set-resend-key FILE      (the key on standard input)
  claktory-account relay-token-pubkey --secrets FILE
  claktory-account relay-token-account --secrets FILE --db FILE (--email ADDRESS | --account ID)
  claktory-account delete-account --db FILE --email ADDRESS (--confirm ADDRESS | --dry-run)

serve options:
  --listen ADDRESS        where to listen (127.0.0.1:8080)
  --trust-proxy           behind a TLS proxy such as Caddy: the client's IP is
                          the last of X-Forwarded-For, and cookies are Secure
  --email PROVIDER        how emails go: cloudflare, resend or folder. Left
                          out: Cloudflare when the secrets file has
                          cloudflare_api_token, else Resend when it has
                          resend_api_key, else the folder of --mail-dir
  --cloudflare-account ID the Cloudflare account that sends (Cloudflare Email
                          Sending, its domain onboarded there)
  --mail-dir DIR          write emails to files in DIR instead of sending them
  --mail-domain DOMAIN    emails come from code@ and notices@ it (auth.claktory.com)
  --account-page TEXT     the account page, as emails write it (claktory.com/account)
  --public-url URL        where the service is, for the mark sign-in emails show
                          (https://account.claktory.com)
  --email-daily-cap N     emails a day at most (90); codes stop there
  --admin-email ADDRESS   who runs the service: told when 80% of the day's
                          emails are used, and shown the usage counts at
                          /account/admin; repeat for more
  --geoip FILE            a GeoIP city file (.mmdb: DB-IP's IP to City Lite, or
                          GeoLite2 City) to know roughly where Claktories are
  --asn FILE              a GeoLite2 ASN file (.mmdb) to name the network a
                          computer asking to join the account is on
  --relay URL             a relay for Claktories to use; repeat for more
  --vouch-claktory-email ADDRESS
                          a claktory.com address pipes may show as verified
                          (none by default); repeat for more
  --service-key-statement FILE
                          the account root's word for the service key, served
                          at well-known (from service-key-statement --out)
  --user-apps SOCKET      the user-apps worker's socket (claktory-user-apps
                          serve --socket); without it, /v1/apps/ answers 503
  --user-apps-uid UID     the worker's user: whatever listens on the socket
                          must run as it, or it's sent nothing (needed with
                          --user-apps)
  --review-account FILE   a store reviewers' account: FILE's one line,
                          `<email> <salt> <sha256 of salt and code, hex>`, lets
                          that email sign in with that 6-digit code instead of
                          an emailed one (nothing is sent to it); off while
                          FILE isn't there; repeat for a second store (2 at
                          most, each its own email)
  --review-claktory-key FILE
                          the review box's backend key (base64url, one line):
                          the only Claktory a review email signs in; while
                          FILE isn't there, none does
  --review-only           a service for the store reviewers alone: every email
                          but a --review-account's is refused at sign-in
                          (403 review_only), so nobody else can use it
  --web-approval          the account page's Delete account and Remove wait for
                          approval on one of the account's devices, once it
                          has one that may approve; turn on once the apps
                          show these requests

init-secrets writes new keys to FILE (never over one): back up its k_share and
signing_key offline.

rotate-secrets replaces the keys named (at least one), keeping the rest, after
copying FILE as it was to FILE.before-<time>. A new signing key: every
Claktory signs in again, and its secrets open by themselves after. A new
k_share: every Claktory's secrets open only with its recovery key, once.
Restart the service to use them. To send email, set-cloudflare-token puts a Cloudflare API
token with Email Sending: Edit in it (or set-resend-key a Resend key).

service-key-statement prints the statement that the service's key is its own
(for https://account.claktory.com, or --service URL), from now. Sign exactly
those bytes offline with the account root (ed25519), then give the text, the
signature as ROOT-ID:BASE64 and --out: it checks them and writes the file
--service-key-statement serves. Claktories take a new key only with one, newer
than the last. check-statement fetches URL's well-known and checks its
statement against the roots, as Claktory does; it fails when it's missing or
wrong.

ai-reports prints the replies people reported (Report this reply) that are
still kept, oldest first: those after --after's id (0), at most --most (50),
and the --after that shows the next ones. It only reads the database. Text
shows each report's characters that could act on a terminal as their codes;
json gives them as they were sent, for another program.

backup writes a consistent copy of the database to DIR, while it's in use, and
keeps the newest N copies (14).

delete-account deletes the account with that email as its owner's Delete
account does: its Claktories are signed out, its devices removed, its
user-level apps queued to forget it, and only anonymous totals kept. It
first prints how many accounts, Claktories and devices it deletes, never the
email; --confirm must repeat the email exactly, and --dry-run prints the
counts and changes nothing. An email no account has is refused.

relay-token-pubkey prints the public half of the key relay tokens are signed
with (64 hex), for the relays' key file. It's derived from k_share, so a new
k_share makes a new one: give the relays both until the old tokens expire
(7 days). relay-token-account prints the opaque id (`a`, 32 hex) an account's
relay tokens carry, for the relays' denylist.
";

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let command = if args.first().is_some_and(|arg| !arg.starts_with('-')) { args.remove(0) } else { "serve".to_owned() };
    let result = match command.as_str() {
        "serve" => serve(&args),
        "init-secrets" => init_secrets(&args),
        "rotate-secrets" => rotate_secrets(&args),
        "service-key-statement" => service_key_statement(&args),
        "check-statement" => check_statement(&args),
        "stats" => stats(&args),
        "ai-reports" => ai_reports(&args),
        "backup" => backup(&args),
        "set-resend-key" => set_resend_key(&args),
        "set-cloudflare-token" => set_cloudflare_token(&args),
        "relay-token-pubkey" => relay_token_pubkey(&args),
        "relay-token-account" => relay_token_account(&args),
        "delete-account" => delete_account(&args),
        "help" => {
            print!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command {other}\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("claktory-account: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Options as `--name value` pairs and `--flag`s.
struct Options(Vec<String>);

impl Options {
    fn value(&self, name: &str) -> Result<Option<String>, String> {
        match self.0.iter().position(|arg| arg == name) {
            None => Ok(None),
            Some(at) => {
                self.0.get(at + 1).filter(|value| !value.starts_with("--")).cloned().map(Some).ok_or(format!("{name} needs a value"))
            }
        }
    }

    fn values(&self, name: &str) -> Vec<String> {
        self.0.windows(2).filter(|pair| pair[0] == name).map(|pair| pair[1].clone()).collect()
    }

    fn flag(&self, name: &str) -> bool {
        self.0.iter().any(|arg| arg == name)
    }

    fn required(&self, name: &str) -> Result<String, String> {
        self.value(name)?.ok_or(format!("{name} is needed\n\n{USAGE}"))
    }

    fn check(&self, known: &[&str], flags: &[&str]) -> Result<(), String> {
        let mut at = 0;
        while at < self.0.len() {
            let arg = self.0[at].as_str();
            if flags.contains(&arg) {
                at += 1;
            } else if known.contains(&arg) {
                at += 2;
            } else {
                return Err(format!("unknown option {arg}\n\n{USAGE}"));
            }
        }
        Ok(())
    }
}

fn serve(args: &[String]) -> Result<(), String> {
    let options = Options(args.to_vec());
    options.check(
        &[
            "--db",
            "--secrets",
            "--listen",
            "--email",
            "--cloudflare-account",
            "--mail-dir",
            "--mail-domain",
            "--account-page",
            "--public-url",
            "--email-daily-cap",
            "--admin-email",
            "--relay",
            "--vouch-claktory-email",
            "--geoip",
            "--asn",
            "--service-key-statement",
            "--user-apps",
            "--user-apps-uid",
            "--review-account",
            "--review-claktory-key",
        ],
        &["--trust-proxy", "--review-only", "--web-approval"],
    )?;
    let db = PathBuf::from(options.required("--db")?);
    let secrets = Secrets::load(&PathBuf::from(options.required("--secrets")?))?;
    let listen = options.value("--listen")?.unwrap_or_else(|| "127.0.0.1:8080".to_owned());
    let mut config = Config { trust_proxy: options.flag("--trust-proxy"), relays: options.values("--relay"), ..Config::default() };
    if let Some(domain) = options.value("--mail-domain")? {
        config.mail_domain = domain;
    }
    if let Some(page) = options.value("--account-page")? {
        config.account_page = page;
    }
    if let Some(url) = options.value("--public-url")? {
        config.public_url = url;
    }
    if let Some(cap) = options.value("--email-daily-cap")? {
        config.email_daily_cap = cap.parse().map_err(|_| "--email-daily-cap takes a number")?;
    }
    config.admins = options.values("--admin-email");
    config.vouched_claktory_emails = options.values("--vouch-claktory-email");
    config.user_apps = match (options.value("--user-apps")?, options.value("--user-apps-uid")?) {
        (None, None) => None,
        (Some(socket), Some(uid)) => Some(server::UserApps {
            socket: PathBuf::from(socket),
            uid: uid.parse().map_err(|_| "--user-apps-uid takes a number")?,
        }),
        _ => return Err("--user-apps and --user-apps-uid go together".to_owned()),
    };
    for path in options.values("--review-account") {
        match server::review::ReviewAccount::read(&PathBuf::from(&path))? {
            Some(review) => config.review_accounts.push(review),
            None => tracing::info!("review account: off ({path} isn't there)"),
        }
    }
    server::review::ReviewAccount::check_all(&config.review_accounts)?;
    // Never vouched for: pipes would show it as Claktory's staff.
    if config
        .vouched_claktory_emails
        .iter()
        .any(|email| normalize_email(email).is_some_and(|email| config.review_accounts.iter().any(|review| review.is(&email))))
    {
        return Err("a review account's email can't also be a --vouch-claktory-email".to_owned());
    }
    if !config.review_accounts.is_empty() {
        tracing::info!("review accounts: {} on", config.review_accounts.len());
    }
    config.review_only = options.flag("--review-only");
    config.web_approval = options.flag("--web-approval");
    if config.review_only {
        // Its accounts are the reviewers': none reads as Claktory's staff.
        if !config.vouched_claktory_emails.is_empty() {
            return Err("a --review-only service vouches for no one: leave out --vouch-claktory-email".to_owned());
        }
        tracing::info!("review only: no email but a review account's signs in");
    }
    if let Some(path) = options.value("--review-claktory-key")? {
        config.review_claktory_key = server::review::read_claktory_key(&PathBuf::from(&path))?;
        if config.review_claktory_key.is_none() {
            tracing::info!("review box: none ({path} isn't there), so no Claktory signs in with a review email");
        }
    }
    let service_key = claktory_account::protocol::b64(secrets.signing_key.verifying_key().to_bytes());
    if let Some(path) = options.value("--service-key-statement")? {
        // A wrong one isn't served, rather than stopping the service: check-statement catches it.
        match server::statement::read(&PathBuf::from(&path), &service_key, claktory_account::protocol::ACCOUNT_ROOTS) {
            Ok(signed) => config.service_key_statement = Some(signed),
            Err(error) => tracing::error!("not serving the service-key statement in {path}: {error}"),
        }
    }
    if let Some(path) = options.value("--geoip")? {
        let path = PathBuf::from(path);
        if path.exists() {
            config.locator = Some(Arc::new(server::geo::GeoIp::open(&path)?));
        } else {
            tracing::warn!("no GeoIP file at {} yet: places stay unknown until it's there and the service restarts", path.display());
        }
    }
    if let Some(path) = options.value("--asn")? {
        let path = PathBuf::from(path);
        if path.exists() {
            config.networks = Some(Arc::new(server::geo::GeoIp::open(&path)?));
        } else {
            tracing::warn!("no ASN file at {} yet: networks stay unknown until it's there and the service restarts", path.display());
        }
    }
    let mailer = mailer(&options, &secrets)?;
    if secrets.relay_bearer.is_none() {
        tracing::info!("no relay_bearer in the secrets file: the relay allowlist is off");
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|error| error.to_string())?;
    runtime.block_on(async move {
        let service = Service::new(&db, secrets, config, mailer, server::system_clock())?;
        let listener = tokio::net::TcpListener::bind(&listen).await.map_err(|error| format!("can't listen on {listen}: {error}"))?;
        tracing::info!(
            "listening on {}, service key {}",
            listener.local_addr().map_or(listen.clone(), |address| address.to_string()),
            service.service_key()
        );
        service.spawn_upkeep();
        service.spawn_app_purges();
        tokio::select! {
            result = server::serve(listener, service) => result.map_err(|error| error.to_string()),
            _ = shutdown() => {
                tracing::info!("stopping");
                Ok(())
            }
        }
    })
}

/// How emails go: as `--email` says, or by what's configured.
fn mailer(options: &Options, secrets: &Secrets) -> Result<Arc<dyn Mailer>, String> {
    let dir = options.value("--mail-dir")?;
    let account = options.value("--cloudflare-account")?;
    let provider = match options.value("--email")? {
        Some(provider) => provider,
        None if secrets.cloudflare_api_token.is_some() => "cloudflare".to_owned(),
        None if secrets.resend_api_key.is_some() => "resend".to_owned(),
        None if dir.is_some() => "folder".to_owned(),
        None => {
            return Err(
                "no way to send email: put a Cloudflare API token in the secrets file (set-cloudflare-token) and give --cloudflare-account, or give --mail-dir"
                    .to_owned(),
            );
        }
    };
    let mailer: Arc<dyn Mailer> = match provider.as_str() {
        "cloudflare" => {
            let token = secrets
                .cloudflare_api_token
                .clone()
                .ok_or("--email cloudflare needs cloudflare_api_token in the secrets file (set-cloudflare-token)")?;
            let account = account.ok_or("--email cloudflare needs --cloudflare-account, the account's id")?;
            tracing::info!("emails go through Cloudflare Email Sending");
            Arc::new(mail::Cloudflare::new(token, &account))
        }
        "resend" => {
            let key = secrets.resend_api_key.clone().ok_or("--email resend needs resend_api_key in the secrets file (set-resend-key)")?;
            tracing::info!("emails go through Resend");
            Arc::new(mail::Resend::new(key))
        }
        "folder" => {
            let dir = dir.ok_or("--email folder needs --mail-dir")?;
            tracing::info!("emails are written to {dir}, not sent");
            Arc::new(mail::Folder::new(PathBuf::from(&dir)).map_err(|error| format!("can't use {dir}: {error}"))?)
        }
        other => return Err(format!("--email is cloudflare, resend or folder, not {other}")),
    };
    Ok(mailer)
}

async fn shutdown() {
    #[cfg(unix)]
    {
        let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("a signal handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

fn init_secrets(args: &[String]) -> Result<(), String> {
    let [path] = args else { return Err(format!("init-secrets takes the file to write\n\n{USAGE}")) };
    let secrets = Secrets::create(&PathBuf::from(path))?;
    println!("Wrote {path}. The service key is {}.", claktory_account::protocol::b64(secrets.signing_key.verifying_key().to_bytes()));
    println!("Back up its k_share and signing_key offline: without them no Claktory can unlock after a restart.");
    Ok(())
}

fn rotate_secrets(args: &[String]) -> Result<(), String> {
    let mut path = None;
    let mut rotate = claktory_account::server::Rotate::default();
    for arg in args {
        match arg.as_str() {
            "--signing-key" => rotate.signing_key = true,
            "--k-share" => rotate.k_share = true,
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}\n\n{USAGE}")),
            file if path.is_none() => path = Some(PathBuf::from(file)),
            _ => return Err(format!("rotate-secrets takes one file\n\n{USAGE}")),
        }
    }
    let Some(path) = path else { return Err(format!("rotate-secrets takes the secrets file\n\n{USAGE}")) };
    if !rotate.signing_key && !rotate.k_share {
        return Err(format!("say which key to rotate: --signing-key, --k-share, or both\n\n{USAGE}"));
    }
    let (secrets, before) = Secrets::rotate(&path, rotate, jiff::Timestamp::now().as_second())?;
    let mut said = vec![format!(
        "Rotated {}.",
        if rotate.signing_key && rotate.k_share {
            "the signing key and k_share"
        } else if rotate.signing_key {
            "the signing key"
        } else {
            "k_share"
        }
    )];
    said.push(format!("The file as it was is {}: delete it once the service runs with the new keys.", before.display()));
    if rotate.signing_key {
        said.push(format!(
            "The service key is now {}. Make its statement (service-key-statement), have the account root sign it offline, and serve it with --service-key-statement: Claktories take the new key from it. Any that can't sign in again; their secrets open by themselves after.",
            claktory_account::protocol::b64(secrets.signing_key.verifying_key().to_bytes())
        ));
    }
    if rotate.k_share {
        said.push("Every Claktory's secrets now open only with its recovery key, once.".to_owned());
    }
    said.push("Back up the new keys offline, then restart the service.".to_owned());
    println!("{}", said.join("\n"));
    Ok(())
}

fn service_key_statement(args: &[String]) -> Result<(), String> {
    use claktory_account::protocol::{ACCOUNT_ROOTS, KeyStatement, SignedStatement, b64, verify_statement};
    let options = Options(args.to_vec());
    options.check(&["--secrets", "--service", "--text", "--signature", "--out"], &[])?;
    let secrets = Secrets::load(&PathBuf::from(options.required("--secrets")?))?;
    let key = b64(secrets.signing_key.verifying_key().to_bytes());
    let Some(text_path) = options.value("--text")? else {
        let service = options.value("--service")?.unwrap_or_else(|| "https://account.claktory.com".to_owned());
        let service = service.trim_end_matches('/').to_owned();
        let statement = KeyStatement { service, key, from: jiff::Timestamp::now().as_second() };
        if KeyStatement::parse(&statement.text()).as_ref() != Some(&statement) {
            return Err(format!("{} can't go in a statement", statement.service));
        }
        print!("{}", statement.text());
        return Ok(());
    };
    let text = std::fs::read_to_string(&text_path).map_err(|error| format!("{text_path}: {error}"))?;
    let signed = SignedStatement { text, signature: options.required("--signature")?.trim().to_owned() };
    let statement = verify_statement(&signed, ACCOUNT_ROOTS)?;
    if statement.key != key {
        return Err(format!("the statement is for the key {}, not this service's {key}", statement.key));
    }
    let out = PathBuf::from(options.required("--out")?);
    let json = serde_json::to_string_pretty(&signed).map_err(|error| error.to_string())?;
    std::fs::write(&out, format!("{json}\n")).map_err(|error| format!("{}: {error}", out.display()))?;
    println!(
        "{} holds the statement for {} from {}. Serve it with --service-key-statement {}, then run check-statement {}.",
        out.display(),
        statement.service,
        statement.from,
        out.display(),
        statement.service
    );
    Ok(())
}

/// What a Claktory sees at `url`'s well-known, checked as it checks it.
fn check_statement(args: &[String]) -> Result<(), String> {
    let [url] = args else { return Err(format!("check-statement takes the service's address\n\n{USAGE}")) };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|error| error.to_string())?;
    let statement = runtime.block_on(server::statement::check(url, claktory_account::protocol::ACCOUNT_ROOTS))?;
    println!("{}: the statement holds for its key {}, from {}.", statement.service, statement.key, statement.from);
    Ok(())
}

fn relay_token_pubkey(args: &[String]) -> Result<(), String> {
    let options = Options(args.to_vec());
    options.check(&["--secrets"], &[])?;
    let secrets = Secrets::load(&PathBuf::from(options.required("--secrets")?))?;
    println!("{}", server::relay_token::Keys::derive(&secrets.k_share).public_hex());
    Ok(())
}

fn relay_token_account(args: &[String]) -> Result<(), String> {
    let options = Options(args.to_vec());
    options.check(&["--secrets", "--db", "--email", "--account"], &[])?;
    let secrets = Secrets::load(&PathBuf::from(options.required("--secrets")?))?;
    let account = match (options.value("--email")?, options.value("--account")?) {
        (Some(email), None) => {
            let db = PathBuf::from(options.required("--db")?);
            let conn = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|error| format!("can't open {}: {error}", db.display()))?;
            let email = normalize_email(&email).ok_or("that isn't an email address")?;
            conn.query_row("SELECT id FROM accounts WHERE email = ?1", [&email], |row| row.get::<_, String>(0))
                .map_err(|_| format!("no account has the email {email}"))?
        }
        (None, Some(account)) => account,
        _ => return Err("give --email or --account".to_owned()),
    };
    println!("{}", server::relay_token::Keys::derive(&secrets.k_share).account(&account));
    Ok(())
}

fn delete_account(args: &[String]) -> Result<(), String> {
    let options = Options(args.to_vec());
    options.check(&["--db", "--email", "--confirm"], &["--dry-run"])?;
    let path = PathBuf::from(options.required("--db")?);
    let given = options.required("--email")?;
    let dry_run = options.flag("--dry-run");
    if !dry_run && options.value("--confirm")?.as_deref() != Some(given.as_str()) {
        return Err("--confirm must repeat the email exactly (or give --dry-run)".to_owned());
    }
    let email = normalize_email(&given).ok_or("that isn't an email address")?;
    let mut conn = server::db::open(&path).map_err(|error| format!("can't open {}: {error}", path.display()))?;
    let account = server::db::account_by_email(&conn, &email)
        .map_err(|error| error.to_string())?
        .ok_or("no account has that email: nothing deleted")?;
    let claktories = server::db::claktories(&conn, &account.id).map_err(|error| error.to_string())?.len();
    let devices = server::db::devices(&conn, &account.id).map_err(|error| error.to_string())?.len();
    println!("Accounts: 1\nClaktories: {claktories}\nDevices: {devices}");
    if dry_run {
        println!("Dry run: nothing deleted.");
        return Ok(());
    }
    // The running service asks its user-apps worker within a minute, or
    // leaves it queued when it runs none.
    server::db::delete_account(&mut conn, &account, true, jiff::Timestamp::now().as_second()).map_err(|error| error.to_string())?;
    tracing::info!(email = %server::db::email_key("deleted", &email), "deleted from the command line: account {}", account.id);
    println!("Deleted. Its user-level apps are queued to forget it.");
    Ok(())
}

fn stats(args: &[String]) -> Result<(), String> {
    let options = Options(args.to_vec());
    options.check(&["--db", "--format"], &[])?;
    let db = PathBuf::from(options.required("--db")?);
    let charts = match options.value("--format")?.as_deref() {
        None | Some("text") => false,
        Some("charts-json") => true,
        Some(other) => return Err(format!("--format is text or charts-json, not {other}")),
    };
    let conn = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| format!("can't open {}: {error}", db.display()))?;
    let now = jiff::Timestamp::now().as_second();
    if charts {
        println!("{}", server::stats::export(&conn, now)?);
    } else {
        print!("{}", server::stats::report(&conn, now).map_err(|error| error.to_string())?);
    }
    Ok(())
}

fn ai_reports(args: &[String]) -> Result<(), String> {
    let options = Options(args.to_vec());
    options.check(&["--db", "--after", "--most", "--format"], &[])?;
    let db = PathBuf::from(options.required("--db")?);
    let after = match options.value("--after")? {
        Some(after) => after.parse().ok().filter(|after: &i64| *after >= 0).ok_or("--after takes a report's id")?,
        None => 0,
    };
    let most = match options.value("--most")? {
        Some(most) => most.parse().ok().filter(|most: &usize| *most > 0).ok_or("--most takes a number above 0")?,
        None => 50,
    };
    let json = match options.value("--format")?.as_deref() {
        None | Some("text") => false,
        Some("json") => true,
        Some(other) => return Err(format!("--format is text or json, not {other}")),
    };
    let conn = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| format!("can't open {}: {error}", db.display()))?;
    let (reports, more) = server::reports::kept(&conn, jiff::Timestamp::now().as_second(), after, most).map_err(|error| error.to_string())?;
    if json {
        let next = if more { reports.last().map(|last| last.id) } else { None };
        let answer = serde_json::json!({"reports": reports, "next_after": next});
        println!("{}", serde_json::to_string_pretty(&answer).map_err(|error| error.to_string())?);
    } else {
        print!("{}", server::reports::text(&reports, more));
    }
    Ok(())
}

fn backup(args: &[String]) -> Result<(), String> {
    let options = Options(args.to_vec());
    options.check(&["--db", "--to", "--keep"], &[])?;
    let db = PathBuf::from(options.required("--db")?);
    let dir = PathBuf::from(options.required("--to")?);
    let keep = match options.value("--keep")? {
        Some(keep) => keep.parse().ok().filter(|keep| *keep > 0).ok_or("--keep takes a number above 0")?,
        None => 14,
    };
    let written = server::db::backup(&db, &dir, keep, jiff::Timestamp::now().as_second())?;
    println!("Wrote {}", written.display());
    Ok(())
}

fn set_cloudflare_token(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err(format!("set-cloudflare-token takes the secrets file, and the token on standard input\n\n{USAGE}"));
    };
    let mut token = zeroize::Zeroizing::new(String::new());
    std::io::stdin().read_line(&mut token).map_err(|error| error.to_string())?;
    Secrets::set_cloudflare_token(&PathBuf::from(path), token.trim())?;
    println!("Set the Cloudflare token in {path}. Restart the service to use it.");
    Ok(())
}

fn set_resend_key(args: &[String]) -> Result<(), String> {
    let [path] = args else { return Err(format!("set-resend-key takes the secrets file, and the key on standard input\n\n{USAGE}")) };
    let mut key = zeroize::Zeroizing::new(String::new());
    std::io::stdin().read_line(&mut key).map_err(|error| error.to_string())?;
    Secrets::set_resend_key(&PathBuf::from(path), key.trim())?;
    println!("Set the Resend key in {path}. Restart the service to use it.");
    Ok(())
}
