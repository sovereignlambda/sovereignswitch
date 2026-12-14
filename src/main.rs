use aws_lc_rs::digest;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use rand::{RngExt, distr::Alphanumeric};
use std::any::Any;
use std::borrow::Cow;
use std::convert::Infallible;
use std::error::Error;
use std::fmt::Write;
use std::io::ErrorKind;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::{
    env, fs,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
    process::exit,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use http_body_util::{BodyExt, Collected, Full, Limited};
use hyper::body::{Body, Bytes};
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, Uri};
use hyper_util::rt::TokioIo;
use lettre::{
    Message, SmtpTransport, Transport, message::header::ContentType,
    transport::smtp::authentication::Credentials,
};
use quick_xml::Reader;
use quick_xml::events::Event;
use rustls_pki_types::ServerName;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use ureq::Agent;

const HN_TOP_STORIES_URL: &str = "https://hacker-news.firebaseio.com/v0/topstories.json";
const HN_ITEM_URL: &str = "https://hacker-news.firebaseio.com/v0/item";
const YAHOO_CHART_URL: &str = "https://query1.finance.yahoo.com/v8/finance/chart";
const CNBC_FINANCE_FEED_URL: &str = "https://www.cnbc.com/id/10000664/device/rss/rss.html";
const CNBC_BUSINESS_FEED_URL: &str = "https://www.cnbc.com/id/10001147/device/rss/rss.html";
const ZEROHEDGE_FEED_URL: &str = "https://cms.zerohedge.com/fullrss2.xml";
const MAX_BRIEFING_BODY_BYTES: u64 = 1_048_576;
const MAX_BRIEFING_TICKERS: usize = 20;
const ACTIVATION_MESSAGE: &str = "This file is being delivered to you as arranged.";
const MAX_PAYLOAD_BYTES: u64 = 18 * 1024 * 1024;
const ACTIVATION_NOTICE_MESSAGE: &str = "Activated. Delivery to recipients is under way.";
const SECS_PER_DAY: u64 = 86_400;
const SIGNAL_TIMEOUT: Duration = Duration::from_secs(30);
const SIGNAL_PAYLOAD_TIMEOUT: Duration = Duration::from_mins(5);
const MIN_PASSPHRASE_CHARS: usize = 16;
const MAX_CONNECTIONS: usize = 64;
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_FORM_BYTES: usize = 1024;
const HEARTBEAT_FORM: &str = "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><form method=\"post\"><input type=\"password\" name=\"passphrase\" aria-label=\"Password\" minlength=\"16\" autocomplete=\"off\" autofocus required> <input type=\"submit\" value=\"Submit\"></form>";
const USAGE: &str = "Usage: sovereignswitch <payload-file>";
const VARIABLES: [(&str, &str); 23] = [
    (
        "SS_SENDER_EMAIL",
        "Mailbox that sends all email. Needed for email delivery.",
    ),
    (
        "SS_OPERATOR_EMAIL",
        "Address that receives check-ins and the activation notice. Default: SS_SENDER_EMAIL.",
    ),
    (
        "SS_EMAIL_RECIPIENTS",
        "Comma-separated addresses that receive the payload. Needed for email delivery.",
    ),
    (
        "SS_SENDER_EMAIL_PASSWORD",
        "SMTP password for the sender. Needed for email delivery.",
    ),
    (
        "SS_ACTIVATION_THRESHOLD",
        "Days without a heartbeat before the switch fires. Default: 7.",
    ),
    (
        "SS_CHECKIN_INTERVAL_DAYS",
        "Days between check-ins, at most the threshold. Default: 1.",
    ),
    (
        "SS_CHECKIN_TIME",
        "Time of day for check-ins, HH:MM in 24-hour UTC. Default: 08:00.",
    ),
    (
        "SS_BIND_ADDRESS",
        "IP address the HTTP server listens on. Default: 127.0.0.1.",
    ),
    (
        "SS_BIND_PORT",
        "Port the HTTP server listens on. Default: 6969.",
    ),
    (
        "SS_PUBLIC_URL",
        "Base URL of the heartbeat link, http:// or https://. Default: http://localhost:<SS_BIND_PORT>.",
    ),
    (
        "SS_SMTP_HOST",
        "SMTP host name or IP address, without a scheme or a port. Default: smtp.gmail.com.",
    ),
    (
        "SS_SMTP_PORT",
        "SMTP port, implicit TLS only. Default: 465.",
    ),
    (
        "SS_WARNING_WINDOW_DAYS",
        "Days before activation at which check-ins show a warning banner. Default: 2.",
    ),
    (
        "SS_SIGNAL_API_URL",
        "Base URL of the signal-cli-rest-api bridge. Needed for Signal delivery.",
    ),
    (
        "SS_SIGNAL_API_USER",
        "Basic auth user for the bridge; set together with SS_SIGNAL_API_PASSWORD.",
    ),
    (
        "SS_SIGNAL_API_PASSWORD",
        "Basic auth password for the bridge.",
    ),
    (
        "SS_SIGNAL_FROM_NUMBER",
        "Signal account number that sends, as + and 7 to 15 digits. Needed for Signal delivery.",
    ),
    (
        "SS_SIGNAL_RECIPIENTS",
        "Comma-separated numbers or group IDs (group.<id>) that receive the payload. Needed for Signal delivery.",
    ),
    (
        "SS_SIGNAL_OPERATOR_NUMBER",
        "Number that receives check-ins and the activation notice. Default: SS_SIGNAL_FROM_NUMBER.",
    ),
    (
        "SS_SIGNAL_CHECKIN_FALLBACK_HOURS",
        "Hours, 1 to 23, before an unanswered Signal check-in is followed by email. Default: 2.",
    ),
    (
        "SS_HEARTBEAT_PASSPHRASE_HASH",
        "SHA-256 hash, 64 hex characters, of the heartbeat passphrase. Required.",
    ),
    (
        "SS_BRIEFING_SECTIONS",
        "Comma-separated briefing sections, or none. Default: prices,zerohedge,cnbcfinance,cnbcbusiness,hn.",
    ),
    (
        "SS_BRIEFING_TICKERS",
        "Up to 20 comma-separated Yahoo Finance symbols, as SYMBOL or Label:SYMBOL. Default: BTC:BTC-USD,Gold:GC=F,Silver:SI=F.",
    ),
];

static POISON_WARNED: AtomicBool = AtomicBool::new(false);
static CHECKIN_UNDELIVERED: AtomicBool = AtomicBool::new(false);
static ACTIVATED: AtomicBool = AtomicBool::new(false);
static FAILED_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
static CHECKIN_FAILURES: AtomicUsize = AtomicUsize::new(0);
static RETRY_FAILURES: AtomicUsize = AtomicUsize::new(0);
static ACTIVATION_FAILURES: AtomicUsize = AtomicUsize::new(0);

// println! and eprintln! panic when the stream cannot be written (full disk,
// closed pipe), which would abort a check-in or a delivery before it is sent.
macro_rules! log {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

macro_rules! log_err {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

struct SwitchState {
    last_opened_time: Mutex<Instant>,
    activated_at: Mutex<Option<SystemTime>>,
    secret_token: String,
}

#[derive(Default)]
struct CheckinState {
    pending: Mutex<bool>,
    signal_cycle: Mutex<Option<Instant>>,
}

#[derive(Clone)]
struct EmailConfig {
    sender: Mailbox,
    operator: Mailbox,
    recipients: Vec<Mailbox>,
    password: String,
    smtp_host: String,
    smtp_port: u16,
}

#[derive(Clone)]
struct SignalConfig {
    api_url: String,
    from_number: String,
    operator_number: String,
    recipients: Vec<String>,
    api_auth: Option<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BriefingSource {
    Prices,
    ZeroHedge,
    Finance,
    Business,
    HackerNews,
}

#[derive(Clone)]
struct BriefingConfig {
    sections: Vec<BriefingSource>,
    tickers: Vec<(String, String)>,
}

#[derive(Clone)]
struct Config {
    activation_threshold_days: u64,
    checkin_interval_days: u64,
    checkin_time: Duration,
    warning_window_days: u64,
    listen_addr: SocketAddr,
    public_url: String,
    signal_checkin_fallback_hours: u64,
    briefing: BriefingConfig,
    email: Option<EmailConfig>,
    signal: Option<SignalConfig>,
}

fn trimmed_env(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn env_or_default<T>(
    key: &str,
    default: T,
    expected: &str,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<T, String> {
    let Some(raw) = trimmed_env(key) else {
        return Ok(default);
    };
    parse(&raw).ok_or_else(|| format!("ERROR: {key} is invalid, expected {expected}: {raw}"))
}

fn parse_positive<T: std::str::FromStr + PartialOrd + Default>(raw: &str) -> Option<T> {
    raw.parse().ok().filter(|value| *value > T::default())
}

fn unknown_variables(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut unknown: Vec<String> = names
        .filter(|name| name.starts_with("SS_") && !VARIABLES.iter().any(|(known, _)| known == name))
        .collect();
    unknown.sort();
    unknown
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| {
        if !POISON_WARNED.swap(true, Ordering::Relaxed) {
            log_err!("WARNING: recovered a mutex poisoned by a panicked thread.");
        }

        poisoned.into_inner()
    })
}

fn split_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(String::from)
        .collect()
}

fn parse_briefing_sections(raw: &str) -> Option<Vec<BriefingSource>> {
    let names = split_list(raw);
    if matches!(names.as_slice(), [name] if name.eq_ignore_ascii_case("none")) {
        return Some(Vec::new());
    }

    let mut sections = Vec::new();
    for name in &names {
        let section = match name.to_ascii_lowercase().as_str() {
            "prices" => BriefingSource::Prices,
            "zerohedge" => BriefingSource::ZeroHedge,
            "cnbcfinance" => BriefingSource::Finance,
            "cnbcbusiness" => BriefingSource::Business,
            "hn" => BriefingSource::HackerNews,
            _ => return None,
        };
        if sections.contains(&section) {
            return None;
        }

        sections.push(section);
    }

    (!sections.is_empty()).then_some(sections)
}

fn parse_briefing_tickers(raw: &str) -> Option<Vec<(String, String)>> {
    let entries = split_list(raw);
    if entries.is_empty() || entries.len() > MAX_BRIEFING_TICKERS {
        return None;
    }

    entries
        .iter()
        .map(|entry| {
            let (label, symbol) = entry
                .split_once(':')
                .map_or((entry.as_str(), entry.as_str()), |(label, symbol)| {
                    (label.trim(), symbol.trim())
                });
            let valid =
                !label.is_empty() && !symbol.is_empty() && !symbol.contains(char::is_whitespace);
            valid.then(|| (label.to_owned(), symbol.to_owned()))
        })
        .collect()
}

impl BriefingConfig {
    fn from_env() -> Result<Self, String> {
        let sections = env_or_default(
            "SS_BRIEFING_SECTIONS",
            vec![
                BriefingSource::Prices,
                BriefingSource::ZeroHedge,
                BriefingSource::Finance,
                BriefingSource::Business,
                BriefingSource::HackerNews,
            ],
            "none, or a comma-separated list of prices, zerohedge, cnbcfinance, cnbcbusiness and hn, each at most once",
            parse_briefing_sections,
        )?;
        let tickers = env_or_default(
            "SS_BRIEFING_TICKERS",
            vec![
                (String::from("BTC"), String::from("BTC-USD")),
                (String::from("Gold"), String::from("GC=F")),
                (String::from("Silver"), String::from("SI=F")),
            ],
            &format!(
                "1 to {MAX_BRIEFING_TICKERS} comma-separated SYMBOL or Label:SYMBOL entries, with no whitespace inside a symbol"
            ),
            parse_briefing_tickers,
        )?;

        Ok(Self { sections, tickers })
    }
}

fn parse_smtp_host(raw: &str) -> Option<String> {
    ServerName::try_from(raw).is_ok().then(|| raw.to_owned())
}

fn build_email_config(
    sender: Option<String>,
    recipients_raw: Option<String>,
    password: Option<String>,
    operator: Option<String>,
    smtp_host: String,
    smtp_port: u16,
) -> Result<Option<EmailConfig>, String> {
    let recipients = recipients_raw
        .map(|raw| split_list(&raw))
        .filter(|recipients| !recipients.is_empty());

    let (sender, recipients, password) = match (sender, recipients, password) {
        (Some(sender), Some(recipients), Some(password)) => (sender, recipients, password),
        (None, None, None) => return Ok(None),
        _ => {
            return Err(String::from(
                "ERROR: Email delivery needs SS_SENDER_EMAIL, SS_EMAIL_RECIPIENTS and SS_SENDER_EMAIL_PASSWORD; set all three or none.",
            ));
        }
    };

    let sender: Mailbox = sender.parse().map_err(|_| {
        format!("ERROR: SS_SENDER_EMAIL is invalid, expected an email address: {sender}")
    })?;
    let operator = match operator {
        Some(operator) => operator.parse().map_err(|_| {
            format!("ERROR: SS_OPERATOR_EMAIL is invalid, expected an email address: {operator}")
        })?,
        None => sender.clone(),
    };
    let recipients = recipients
        .iter()
        .map(|recipient| {
            recipient
                .parse()
                .map_err(|_| format!("ERROR: SS_EMAIL_RECIPIENTS has an invalid entry, expected an email address: {recipient}"))
        })
        .collect::<Result<Vec<Mailbox>, String>>()?;

    Ok(Some(EmailConfig {
        sender,
        operator,
        recipients,
        password,
        smtp_host,
        smtp_port,
    }))
}

fn is_signal_number(raw: &str) -> bool {
    raw.strip_prefix('+').is_some_and(|digits| {
        (7..=15).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
    })
}

// The bridge names a group "group." plus the base64 of signal-cli's own base64
// group ID, and refuses anything that does not decode twice to 32 bytes.
fn is_signal_group(raw: &str) -> bool {
    raw.strip_prefix("group.")
        .and_then(|id| STANDARD.decode(id).ok())
        .and_then(|id| STANDARD.decode(id).ok())
        .is_some_and(|id| id.len() == 32)
}

fn build_signal_config(
    api_url: Option<String>,
    from_number: Option<String>,
    recipients_raw: Option<String>,
    operator_number: Option<String>,
    api_user: Option<String>,
    api_password: Option<String>,
) -> Result<Option<SignalConfig>, String> {
    let recipients = recipients_raw
        .map(|raw| split_list(&raw))
        .filter(|recipients| !recipients.is_empty());

    let api_auth = match (api_user, api_password) {
        (Some(user), Some(password)) => Some((user, password)),
        (None, None) => None,
        _ => {
            return Err(String::from(
                "ERROR: Signal bridge auth needs SS_SIGNAL_API_USER and SS_SIGNAL_API_PASSWORD; set both or neither.",
            ));
        }
    };

    let (api_url, from_number, recipients) = match (api_url, from_number, recipients) {
        (Some(api_url), Some(from_number), Some(recipients)) => (api_url, from_number, recipients),
        (None, None, None) => return Ok(None),
        _ => {
            return Err(String::from(
                "ERROR: Signal delivery needs SS_SIGNAL_API_URL, SS_SIGNAL_FROM_NUMBER and SS_SIGNAL_RECIPIENTS; set all three or none.",
            ));
        }
    };

    if !is_safe_link(&api_url) {
        return Err(format!(
            "ERROR: SS_SIGNAL_API_URL is invalid, expected a URL starting with http:// or https://: {api_url}"
        ));
    }

    if is_plain_http_to_another_host(&api_url) {
        log_err!(
            "WARNING: SS_SIGNAL_API_URL is plain http to another host; the bridge credentials, every check-in link and the payload cross the network unencrypted, and a forged reply can mark a payload as delivered. Use https:// unless the path is private (a container network or a VPN)."
        );
    }

    if !is_signal_number(&from_number) {
        return Err(format!(
            "ERROR: SS_SIGNAL_FROM_NUMBER is invalid, expected + and 7 to 15 digits: {from_number}"
        ));
    }

    let operator_number = operator_number.unwrap_or_else(|| from_number.clone());
    if !is_signal_number(&operator_number) {
        return Err(format!(
            "ERROR: SS_SIGNAL_OPERATOR_NUMBER is invalid, expected + and 7 to 15 digits: {operator_number}"
        ));
    }

    if let Some(recipient) = recipients
        .iter()
        .find(|recipient| !is_signal_number(recipient) && !is_signal_group(recipient))
    {
        return Err(format!(
            "ERROR: SS_SIGNAL_RECIPIENTS has an invalid entry, expected + and 7 to 15 digits or a group ID copied whole from the bridge's group list (group.<id>): {recipient}"
        ));
    }

    Ok(Some(SignalConfig {
        api_url,
        from_number,
        operator_number,
        recipients,
        api_auth,
    }))
}

impl Config {
    #[allow(clippy::too_many_lines)]
    fn from_env() -> Result<Self, String> {
        const WHOLE_DAYS: &str = "a whole number of days, 1 or more";
        const PORT: &str = "a port from 1 to 65535";

        let unknown =
            unknown_variables(env::vars_os().map(|(name, _)| name.to_string_lossy().into_owned()));
        if !unknown.is_empty() {
            return Err(format!(
                "ERROR: Unknown variable name, check the spelling: {}",
                unknown.join(", ")
            ));
        }

        let activation_threshold_days =
            env_or_default("SS_ACTIVATION_THRESHOLD", 7, WHOLE_DAYS, parse_positive)?;
        let checkin_interval_days =
            env_or_default("SS_CHECKIN_INTERVAL_DAYS", 1, WHOLE_DAYS, parse_positive)?;
        if checkin_interval_days > activation_threshold_days {
            return Err(format!(
                "ERROR: SS_CHECKIN_INTERVAL_DAYS ({checkin_interval_days}) is longer than SS_ACTIVATION_THRESHOLD ({activation_threshold_days}); the switch would activate before the second check-in."
            ));
        }

        if checkin_interval_days == activation_threshold_days {
            log_err!(
                "WARNING: SS_ACTIVATION_THRESHOLD equals SS_CHECKIN_INTERVAL_DAYS ({checkin_interval_days}); a check-in can arrive with almost no time left before activation. Use a longer threshold outside testing."
            );
        }

        let checkin_time = env_or_default(
            "SS_CHECKIN_TIME",
            Duration::from_hours(8),
            "HH:MM in 24-hour UTC, such as 08:00",
            |raw| {
                let (hours, minutes) = raw.split_once(':')?;
                let hours = hours.parse::<u64>().ok().filter(|hours| *hours < 24)?;
                let minutes = minutes
                    .parse::<u64>()
                    .ok()
                    .filter(|minutes| *minutes < 60)?;
                Some(Duration::from_secs(hours * 3600 + minutes * 60))
            },
        )?;
        let warning_window_days = env_or_default(
            "SS_WARNING_WINDOW_DAYS",
            2,
            "a whole number of days, 0 or more",
            |raw| raw.parse().ok(),
        )?;
        let bind_address = env_or_default(
            "SS_BIND_ADDRESS",
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            "an IP address, such as 127.0.0.1",
            |raw| raw.parse().ok(),
        )?;
        let bind_port = env_or_default("SS_BIND_PORT", 6969, PORT, parse_positive)?;
        let public_url = match trimmed_env("SS_PUBLIC_URL")
            .map(|url| url.trim_end_matches('/').to_owned())
            .filter(|url| !url.is_empty())
        {
            Some(url) if is_safe_link(&url) => {
                if is_plain_http_to_another_host(&url) {
                    log_err!(
                        "WARNING: SS_PUBLIC_URL is plain http; the heartbeat link and the passphrase cross the network unencrypted. Use https:// outside testing."
                    );
                }

                url
            }
            Some(url) => {
                return Err(format!(
                    "ERROR: SS_PUBLIC_URL is invalid, expected a URL starting with http:// or https://: {url}"
                ));
            }
            None => {
                let local_url = format!("http://localhost:{bind_port}");
                log_err!("WARNING: SS_PUBLIC_URL is not set; check-in links point at {local_url}.");
                local_url
            }
        };
        let smtp_host = env_or_default(
            "SS_SMTP_HOST",
            String::from("smtp.gmail.com"),
            "a bare host name or IP address, without a scheme or a port",
            parse_smtp_host,
        )?;
        let smtp_port = env_or_default("SS_SMTP_PORT", 465, PORT, parse_positive)?;
        let signal_checkin_fallback_hours = env_or_default(
            "SS_SIGNAL_CHECKIN_FALLBACK_HOURS",
            2,
            "a whole number of hours from 1 to 23",
            |raw| raw.parse().ok().filter(|hours| (1..24).contains(hours)),
        )?;

        let email = build_email_config(
            trimmed_env("SS_SENDER_EMAIL"),
            trimmed_env("SS_EMAIL_RECIPIENTS"),
            env::var("SS_SENDER_EMAIL_PASSWORD")
                .ok()
                .filter(|password| !password.is_empty()),
            trimmed_env("SS_OPERATOR_EMAIL"),
            smtp_host,
            smtp_port,
        )?;
        let signal = build_signal_config(
            trimmed_env("SS_SIGNAL_API_URL"),
            trimmed_env("SS_SIGNAL_FROM_NUMBER"),
            trimmed_env("SS_SIGNAL_RECIPIENTS"),
            trimmed_env("SS_SIGNAL_OPERATOR_NUMBER"),
            trimmed_env("SS_SIGNAL_API_USER"),
            trimmed_env("SS_SIGNAL_API_PASSWORD"),
        )?;

        if email.is_none() && signal.is_none() {
            return Err(String::from(
                "ERROR: No delivery channel is configured. Set SS_SENDER_EMAIL, SS_EMAIL_RECIPIENTS and SS_SENDER_EMAIL_PASSWORD for email, SS_SIGNAL_API_URL, SS_SIGNAL_FROM_NUMBER and SS_SIGNAL_RECIPIENTS for Signal, or both.",
            ));
        }

        Ok(Self {
            activation_threshold_days,
            checkin_interval_days,
            checkin_time,
            warning_window_days,
            listen_addr: SocketAddr::new(bind_address, bind_port),
            public_url,
            signal_checkin_fallback_hours,
            briefing: BriefingConfig::from_env()?,
            email,
            signal,
        })
    }
}

fn print_usage() {
    log_err!("{USAGE}\nRun sovereignswitch --help for the environment variables.");
}

fn print_help() {
    log!(
        "{USAGE}\n\nThe payload file is delivered as it is when the switch activates. It cannot be empty or exceed {} MB.\n\nEverything else is set through environment variables. Set the three needed for email delivery, the three needed for Signal delivery, or both.\n",
        MAX_PAYLOAD_BYTES / (1024 * 1024)
    );
    for (name, meaning) in VARIABLES {
        log!("  {name:<34}{meaning}");
    }

    log!(
        "\nTo make SS_HEARTBEAT_PASSPHRASE_HASH, pick a passphrase of at least {MIN_PASSPHRASE_CHARS} characters and run, in bash or zsh:\n  read -rs p && printf %s \"$p\" | sha256sum | cut -d' ' -f1; unset p"
    );
}

fn parse_passphrase_hash(raw: Option<String>) -> Result<String, String> {
    let Some(raw) = raw else {
        return Err(String::from(
            "ERROR: SS_HEARTBEAT_PASSPHRASE_HASH is not set; sovereignswitch --help shows how to make it.",
        ));
    };

    if raw.len() != 64 || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(String::from(
            "ERROR: SS_HEARTBEAT_PASSPHRASE_HASH is invalid: it must be the 64 hex characters of a SHA-256 hash.",
        ));
    }

    Ok(raw.to_ascii_lowercase())
}

fn sha256_hex(input: &str) -> String {
    digest::digest(&digest::SHA256, input.as_bytes())
        .as_ref()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

fn passphrase_matches(provided: &str, hash: &str) -> bool {
    let provided = provided.trim();
    provided.chars().count() >= MIN_PASSPHRASE_CHARS && tokens_match(&sha256_hex(provided), hash)
}

fn build_mailer(email: &EmailConfig) -> Result<SmtpTransport, String> {
    let mailer = SmtpTransport::relay(&email.smtp_host)
        .map_err(|e| format!("ERROR: Failed to setup SMTP relay: {e}"))?
        .port(email.smtp_port)
        .credentials(Credentials::new(
            email.sender.email.to_string(),
            email.password.clone(),
        ))
        .build();

    Ok(mailer)
}

fn get_body(agent: &Agent, url: &str) -> Result<String, ureq::Error> {
    let mut response = agent.get(url).call()?;
    response
        .body_mut()
        .with_config()
        .limit(MAX_BRIEFING_BODY_BYTES)
        .read_to_string()
}

fn html_escape(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(c),
        }
    }

    escaped
}

fn is_safe_link(link: &str) -> bool {
    let lower = link.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn is_plain_http_to_another_host(url: &str) -> bool {
    url.parse::<Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("http")
            && uri.host().is_some_and(|host| {
                let host = host.trim_matches(['[', ']']);
                !host.eq_ignore_ascii_case("localhost")
                    && !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
            })
    })
}

enum BriefingSection {
    Headlines {
        heading: String,
        items: Vec<(String, String)>,
    },
    Prices {
        heading: String,
        items: Vec<(String, String)>,
    },
}

fn briefing_html(sections: &[BriefingSection]) -> String {
    let mut html = String::new();
    for section in sections {
        match section {
            BriefingSection::Headlines { heading, items } => {
                let _ = write!(html, "<h2>{heading}</h2><ul>");
                for (title, link) in items {
                    let _ = write!(
                        html,
                        "<li><a href=\"{}\">{}</a></li>",
                        html_escape(link),
                        html_escape(title)
                    );
                }

                html.push_str("</ul>");
            }
            BriefingSection::Prices { heading, items } => {
                let _ = write!(html, "<h2>{heading}</h2>");
                for (label, amount) in items {
                    let _ = write!(
                        html,
                        "<p>{}: {}</p>",
                        html_escape(label),
                        html_escape(amount)
                    );
                }
            }
        }
    }

    html
}

fn briefing_text(sections: &[BriefingSection]) -> String {
    let mut text = String::new();
    for (index, section) in sections.iter().enumerate() {
        if index > 0 {
            text.push_str("\n\n");
        }

        match section {
            BriefingSection::Headlines { heading, items } => {
                let _ = write!(text, "**{heading}**");
                for (title, link) in items {
                    let _ = write!(text, "\n- {title} ({link})");
                }
            }
            BriefingSection::Prices { heading, items } => {
                let _ = write!(text, "**{heading}**");
                for (label, amount) in items {
                    let _ = write!(text, "\n{label}: {amount}");
                }
            }
        }
    }

    text
}

fn fetch_hn_stories(agent: &Agent) -> Option<BriefingSection> {
    let body = match get_body(agent, HN_TOP_STORIES_URL) {
        Ok(body) => body,
        Err(e) => {
            log_err!("WARNING: Hacker News top stories fetch failed: {e}");
            return None;
        }
    };

    let story_ids: Vec<u64> = match serde_json::from_str(&body) {
        Ok(ids) => ids,
        Err(e) => {
            log_err!("WARNING: Failed to parse Hacker News top stories: {e}");
            return None;
        }
    };

    let mut items = Vec::new();
    for story_id in story_ids.iter().take(5) {
        let Ok(body) = get_body(agent, &format!("{HN_ITEM_URL}/{story_id}.json")) else {
            continue;
        };
        let Ok(story) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        let title = story["title"].as_str().unwrap_or_default();
        let link = story["url"]
            .as_str()
            .filter(|url| is_safe_link(url))
            .map_or_else(
                || format!("https://news.ycombinator.com/item?id={story_id}"),
                str::to_string,
            );
        items.push((title.to_owned(), link));
    }

    if items.is_empty() {
        log_err!("WARNING: No Hacker News stories retrieved.");
        return None;
    }

    Some(BriefingSection::Headlines {
        heading: String::from("Hacker News"),
        items,
    })
}

fn with_commas(amount: f64, decimals: usize) -> String {
    let fixed = format!("{amount:.decimals$}");
    let whole_len = fixed.find('.').unwrap_or(fixed.len());

    let mut grouped = String::with_capacity(fixed.len() + whole_len / 3);
    for (i, c) in fixed.chars().enumerate() {
        if i > 0 && i < whole_len && (whole_len - i).is_multiple_of(3) {
            grouped.push(',');
        }

        grouped.push(c);
    }

    grouped
}

fn quote_amount(body: &str) -> Option<String> {
    let value = serde_json::from_str::<Value>(body).ok()?;
    let meta = &value["chart"]["result"][0]["meta"];
    let price = meta["regularMarketPrice"].as_f64()?;
    let decimals = meta["priceHint"]
        .as_u64()
        .and_then(|hint| usize::try_from(hint).ok())
        .unwrap_or(2)
        .min(10);
    let sign = if price < 0.0 { "-" } else { "" };
    let amount = with_commas(price.abs(), decimals);
    let currency = match meta["instrumentType"].as_str() {
        Some("CURRENCY" | "INDEX") => None,
        _ => meta["currency"].as_str(),
    };

    Some(match currency {
        Some("USD") => format!("{sign}${amount}"),
        Some(currency) => format!("{sign}{amount} {currency}"),
        None => format!("{sign}{amount}"),
    })
}

fn fetch_in_parallel<I: Send, T: Send>(
    inputs: impl IntoIterator<Item = I>,
    fetch: impl Fn(I) -> Option<T> + Sync,
) -> Vec<T> {
    std::thread::scope(|scope| {
        let fetch = &fetch;
        let mut handles = Vec::new();
        for input in inputs {
            handles.push(scope.spawn(move || fetch(input)));
        }

        let mut items = Vec::new();
        for handle in handles {
            if let Some(item) = handle.join().ok().flatten() {
                items.push(item);
            }
        }

        items
    })
}

fn fetch_prices(agent: &Agent, tickers: &[(String, String)]) -> Option<BriefingSection> {
    let items = fetch_in_parallel(tickers, |(label, symbol)| {
        let symbol_path: String = form_urlencoded::byte_serialize(symbol.as_bytes()).collect();
        let url = format!("{YAHOO_CHART_URL}/{symbol_path}?interval=1d&range=1d");
        let body = match get_body(agent, &url) {
            Ok(body) => body,
            Err(e) => {
                log_err!("WARNING: {symbol} price fetch failed: {e}");
                return None;
            }
        };

        let Some(amount) = quote_amount(&body) else {
            log_err!("WARNING: Unexpected {symbol} price response.");
            return None;
        };
        Some((label.clone(), amount))
    });

    if items.is_empty() {
        return None;
    }

    Some(BriefingSection::Prices {
        heading: String::from("Prices"),
        items,
    })
}

fn decode_entity_ref(name: &str) -> Option<String> {
    match name {
        "amp" => Some(String::from("&")),
        "lt" => Some(String::from("<")),
        "gt" => Some(String::from(">")),
        "quot" => Some(String::from("\"")),
        "apos" => Some(String::from("'")),
        _ => {
            let digits = name.strip_prefix('#')?;
            let (radix, digits) = digits
                .strip_prefix(['x', 'X'])
                .map_or((10, digits), |hex| (16, hex));
            let code = u32::from_str_radix(digits, radix).ok()?;
            char::from_u32(code).map(|c| c.to_string())
        }
    }
}

fn rss_headlines(xml: &str) -> Vec<(String, String)> {
    let mut reader = Reader::from_str(xml);
    let mut headlines = Vec::new();
    let mut in_item = false;
    let mut field: Option<&str> = None;
    let mut title = String::new();
    let mut link = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if e.name().into_inner() == "item" => {
                in_item = true;
                title.clear();
                link.clear();
            }
            Ok(Event::Start(e)) if in_item && e.name().into_inner() == "title" => {
                field = Some("title");
            }
            Ok(Event::Start(e)) if in_item && e.name().into_inner() == "link" => {
                field = Some("link");
            }
            Ok(Event::Text(e)) => {
                let raw = e.into_inner();
                let text = quick_xml::escape::unescape(&raw)
                    .unwrap_or_else(|_| Cow::Owned(raw.to_string()));
                if field == Some("title") {
                    title.push_str(&text);
                } else if field == Some("link") {
                    link.push_str(&text);
                }
            }
            Ok(Event::CData(e)) => {
                let text = e.into_inner();
                if field == Some("title") {
                    title.push_str(&text);
                } else if field == Some("link") {
                    link.push_str(&text);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                let Some(decoded) = decode_entity_ref(&e.into_inner()) else {
                    continue;
                };
                if field == Some("title") {
                    title.push_str(&decoded);
                } else if field == Some("link") {
                    link.push_str(&decoded);
                }
            }
            Ok(Event::End(e))
                if e.name().into_inner() == "title" || e.name().into_inner() == "link" =>
            {
                field = None;
            }
            Ok(Event::End(e)) if e.name().into_inner() == "item" => {
                in_item = false;
                if !title.is_empty() && is_safe_link(&link) {
                    headlines.push((std::mem::take(&mut title), std::mem::take(&mut link)));
                    if headlines.len() == 3 {
                        break;
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                log_err!("WARNING: Failed to parse RSS feed: {e}");
                break;
            }
            _ => {}
        }
    }

    headlines
}

fn fetch_feed_headlines(agent: &Agent, feed_url: &str, section: &str) -> Option<BriefingSection> {
    let body = match get_body(agent, feed_url) {
        Ok(body) => body,
        Err(e) => {
            log_err!("WARNING: {section} feed fetch failed: {e}");
            return None;
        }
    };

    let headlines = rss_headlines(&body);
    if headlines.is_empty() {
        log_err!("WARNING: No headlines found in the {section} feed.");
        return None;
    }

    Some(BriefingSection::Headlines {
        heading: section.to_owned(),
        items: headlines,
    })
}

fn fetch_briefing(agent: &Agent, config: &Config) -> Vec<BriefingSection> {
    fetch_in_parallel(&config.briefing.sections, |source| match source {
        BriefingSource::Prices => fetch_prices(agent, &config.briefing.tickers),
        BriefingSource::ZeroHedge => fetch_feed_headlines(agent, ZEROHEDGE_FEED_URL, "ZeroHedge"),
        BriefingSource::Finance => {
            fetch_feed_headlines(agent, CNBC_FINANCE_FEED_URL, "CNBC Finance")
        }
        BriefingSource::Business => {
            fetch_feed_headlines(agent, CNBC_BUSINESS_FEED_URL, "CNBC Business")
        }
        BriefingSource::HackerNews => fetch_hn_stories(agent),
    })
}

enum SwitchStatus {
    Activated(SystemTime),
    Countdown {
        last_opened: SystemTime,
        activates_at: Option<SystemTime>,
        days_remaining: u64,
    },
}

fn format_utc(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let time_of_day = secs % SECS_PER_DAY;

    // Howard Hinnant's civil_from_days, for days counted from 1970-01-01.
    let shifted_days = secs / SECS_PER_DAY + 719_468;
    let era = shifted_days / 146_097;
    let day_of_era = shifted_days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);

    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        time_of_day / 3600,
        time_of_day % 3600 / 60,
        time_of_day % 60
    )
}

fn switch_status(state: &SwitchState, config: &Config) -> SwitchStatus {
    let activated = *lock(&state.activated_at);
    if let Some(activated_at) = activated {
        return SwitchStatus::Activated(activated_at);
    }

    let elapsed = lock(&state.last_opened_time).elapsed();
    let threshold = Duration::from_secs(
        config
            .activation_threshold_days
            .saturating_mul(SECS_PER_DAY),
    );
    let last_opened = SystemTime::now() - elapsed;

    SwitchStatus::Countdown {
        last_opened,
        activates_at: last_opened.checked_add(threshold),
        days_remaining: threshold.saturating_sub(elapsed).as_secs() / SECS_PER_DAY,
    }
}

fn warning_line(days_remaining: u64, last_checkin: bool) -> String {
    let remaining = match days_remaining {
        0 => String::from("less than 24 hours"),
        1 => String::from("1 day"),
        _ => format!("{days_remaining} days"),
    };

    format!(
        "WARNING: {remaining} remaining.{}",
        if last_checkin {
            " This is the last check-in."
        } else {
            ""
        }
    )
}

struct StatusContent {
    banner: Option<String>,
    details: Vec<String>,
}

fn status_content(state: &SwitchState, config: &Config) -> StatusContent {
    match switch_status(state, config) {
        SwitchStatus::Activated(activated_at) => StatusContent {
            banner: Some(format!("ACTIVATED at {}", format_utc(activated_at))),
            details: Vec::new(),
        },
        SwitchStatus::Countdown {
            last_opened,
            activates_at,
            days_remaining,
        } => {
            let mut details = vec![
                format!("Last confirmed: {}", format_utc(last_opened)),
                format!("Days remaining: {days_remaining}"),
            ];
            details.extend(activates_at.map(|at| format!("Deadline: {}", format_utc(at))));
            let last_checkin = days_remaining < config.checkin_interval_days;
            StatusContent {
                banner: (last_checkin || days_remaining <= config.warning_window_days)
                    .then(|| warning_line(days_remaining, last_checkin)),
                details,
            }
        }
    }
}

fn status_block_html(state: &SwitchState, config: &Config) -> String {
    const BANNER_STYLE: &str = "border:2px solid #b71c1c;background:#ffebee;color:#b71c1c;padding:8px;font-weight:bold;margin-bottom:12px";

    let content = status_content(state, config);
    let mut block = String::new();
    if let Some(banner) = content.banner {
        let _ = write!(block, "<div style='{BANNER_STYLE}'>{banner}</div>");
    }

    if !content.details.is_empty() {
        let _ = write!(block, "<div>{}</div>", content.details.join("<br>"));
    }

    block
}

fn status_block_text(state: &SwitchState, config: &Config) -> String {
    let content = status_content(state, config);
    let mut lines: Vec<String> = Vec::new();
    lines.extend(content.banner);
    lines.extend(content.details);
    lines.join("\n")
}

fn send_checkin_email(
    email: &EmailConfig,
    state: &SwitchState,
    config: &Config,
    agent: &Agent,
) -> Result<(), String> {
    let briefing = briefing_html(&fetch_briefing(agent, config));
    let status = status_block_html(state, config);
    let message = Message::builder()
        .from(email.sender.clone())
        .reply_to(email.sender.clone())
        .to(email.operator.clone())
        .subject("Check In")
        .header(ContentType::TEXT_HTML)
        .body(format!(
            "<html><body><h1>Checking in.</h1><p><a href='{public_url}/confirm?token={token}'>Click to confirm.</a></p>{status}{briefing}</body></html>",
            public_url = html_escape(&config.public_url),
            token = state.secret_token,
        ))
        .map_err(|e| format!("ERROR: Failed to encode email body: {e}"))?;

    let mailer = build_mailer(email)?;

    mailer
        .send(&message)
        .map_err(|e| format!("ERROR: Failed to send email: {e}"))?;

    Ok(())
}

fn send_or_arm_retry<T>(pending: &mut bool, send: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(send)).unwrap_or_else(|payload| {
        *pending = true;
        CHECKIN_UNDELIVERED.store(true, Ordering::Relaxed);
        resume_unwind(payload)
    })
}

fn send_checkin_email_and_arm_retry(
    pending: &Mutex<bool>,
    send_email: impl FnOnce() -> Result<(), String>,
) {
    let mut pending = lock(pending);
    *pending = true;
    log!("Sending check in email.");
    match send_or_arm_retry(&mut pending, send_email) {
        Ok(()) => *pending = false,
        Err(msg) => log_err!("{msg}"),
    }

    CHECKIN_UNDELIVERED.store(*pending, Ordering::Relaxed);
}

fn payload_attachment_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || String::from("payload"),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn read_payload(filename: &str) -> Vec<u8> {
    let size = fs::metadata(filename).map_or_else(
        |e| {
            log_err!("ERROR: Cannot read payload file {filename}: {e}");
            print_usage();
            exit(1);
        },
        |metadata| metadata.len(),
    );

    if size > MAX_PAYLOAD_BYTES {
        log_err!(
            "ERROR: payload file cannot exceed {} MB.",
            MAX_PAYLOAD_BYTES / (1024 * 1024)
        );
        print_usage();
        exit(1);
    }

    let payload = fs::read(filename).unwrap_or_else(|e| {
        log_err!("ERROR: Cannot read payload file {filename}: {e}");
        print_usage();
        exit(1);
    });

    if payload.is_empty() {
        log_err!("ERROR: payload file cannot be empty.");
        print_usage();
        exit(1);
    }

    payload
}

fn send_email_payload(
    email: &EmailConfig,
    payload_filename: &str,
    payload: &[u8],
    recipient: &Mailbox,
) -> Result<(), String> {
    let mailer = build_mailer(email)?;

    let content_type = ContentType::parse("application/octet-stream")
        .map_err(|e| format!("ERROR: Failed to parse content type: {e}"))?;

    let attachment =
        Attachment::new(payload_filename.to_string()).body(payload.to_vec(), content_type);

    let message = Message::builder()
        .from(email.sender.clone())
        .reply_to(email.sender.clone())
        .to(recipient.clone())
        .subject("Delivery")
        .multipart(
            MultiPart::mixed()
                .singlepart(SinglePart::plain(ACTIVATION_MESSAGE.to_string()))
                .singlepart(attachment),
        )
        .map_err(|e| format!("ERROR: Failed to encode email body: {e}"))?;

    mailer
        .send(&message)
        .map_err(|e| format!("ERROR: Failed to send activation email to {recipient}: {e}"))?;

    Ok(())
}

fn send_activation_notice(email: &EmailConfig) -> Result<(), String> {
    let mailer = build_mailer(email)?;

    let message = Message::builder()
        .from(email.sender.clone())
        .reply_to(email.sender.clone())
        .to(email.operator.clone())
        .subject("Activated")
        .singlepart(SinglePart::plain(ACTIVATION_NOTICE_MESSAGE.to_string()))
        .map_err(|e| format!("ERROR: Failed to encode email body: {e}"))?;

    mailer
        .send(&message)
        .map_err(|e| format!("ERROR: Failed to send activation notice: {e}"))?;

    Ok(())
}

fn signal_send(
    agent: &Agent,
    signal: &SignalConfig,
    body: &Value,
    timeout: Duration,
    to_group: bool,
) -> Result<(), ureq::Error> {
    let mut request = agent
        .post(format!("{}/v2/send", signal.api_url.trim_end_matches('/')))
        .config()
        .timeout_per_call(Some(timeout))
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    if let Some((user, password)) = &signal.api_auth {
        let credentials = format!("{user}:{password}");
        request = request.header(
            "Authorization",
            format!("Basic {}", STANDARD.encode(credentials)),
        );
    }

    let mut response = request
        .content_type("application/json")
        .send(body.to_string())?;
    let status = response.status();
    let reply = response.body_mut().read_to_string()?;
    let shown: String = reply.chars().take(200).collect();
    if !status.is_success() {
        return Err(ureq::Error::Other(
            format!("the bridge answered {status}: {shown}").into(),
        ));
    }

    if !signal_send_confirmed(&reply, to_group) {
        return Err(ureq::Error::Other(
            format!("the bridge did not confirm the send: {shown}").into(),
        ));
    }

    if reply.contains("\"errors\":") {
        log_err!("WARNING: group members that no retry can reach were left out: {shown}");
    }

    Ok(())
}

fn signal_send_confirmed(reply: &str, to_group: bool) -> bool {
    let Ok(reply) = serde_json::from_str::<Value>(reply) else {
        return false;
    };
    let entries = match &reply {
        Value::Array(entries) => entries.as_slice(),
        entry => std::slice::from_ref(entry),
    };
    // The bridge answers a success status with `errors` only when part of a
    // group got the message. A member who left Signal or changed keys fails
    // every retry too, and the retry repeats the payload to everyone else.
    let only_unreachable_members = |errors: &Value| {
        errors["recipients"].as_array().is_some_and(|missed| {
            !missed.is_empty()
                && missed.iter().all(|member| {
                    matches!(
                        member["reason"].as_str(),
                        Some("UNREGISTERED_FAILURE" | "IDENTITY_FAILURE")
                    )
                })
        })
    };
    !entries.is_empty()
        && entries.iter().all(|entry| {
            !entry["timestamp"].is_null()
                && (entry["errors"].is_null()
                    || (to_group && only_unreachable_members(&entry["errors"])))
        })
}

fn signal_safe_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn signal_request_body(
    signal: &SignalConfig,
    payload_filename: &str,
    payload: &[u8],
    recipients: &[&str],
) -> Value {
    let filename = signal_safe_filename(payload_filename);
    json!({
        "number": signal.from_number,
        "recipients": recipients,
        "message": ACTIVATION_MESSAGE,
        "base64_attachments": [format!(
            "data:application/octet-stream;filename=\"{}\";base64,{}",
            filename,
            STANDARD.encode(payload)
        )],
    })
}

fn send_signal_payload(
    signal: &SignalConfig,
    agent: &Agent,
    payload_filename: &str,
    payload: &[u8],
    recipient: &str,
) -> Result<(), String> {
    signal_send(
        agent,
        signal,
        &signal_request_body(
            signal,
            payload_filename,
            payload,
            std::slice::from_ref(&recipient),
        ),
        SIGNAL_PAYLOAD_TIMEOUT,
        is_signal_group(recipient),
    )
    .map_err(|e| format!("ERROR: Failed to deliver payload to {recipient} over Signal: {e}"))?;

    Ok(())
}

fn signal_checkin_message(
    state: &SwitchState,
    config: &Config,
    briefing: &[BriefingSection],
) -> String {
    let mut message = format!(
        "Checking in.\n\nClick to confirm:\n{public_url}/confirm?token={token}\n\n{status}",
        public_url = config.public_url,
        token = state.secret_token,
        status = status_block_text(state, config),
    );
    let briefing_text = briefing_text(briefing);
    if !briefing_text.is_empty() {
        message.push_str("\n\n");
        message.push_str(&briefing_text);
    }

    message
}

fn send_signal_checkin(
    signal: &SignalConfig,
    briefing_agent: &Agent,
    signal_agent: &Agent,
    state: &SwitchState,
    config: &Config,
) -> Result<(), String> {
    let briefing = fetch_briefing(briefing_agent, config);
    let body = json!({
        "number": signal.from_number,
        "recipients": [signal.operator_number],
        "message": signal_checkin_message(state, config, &briefing),
        "text_mode": "styled",
        "notify_self": true,
    });

    signal_send(signal_agent, signal, &body, SIGNAL_TIMEOUT, false)
        .map_err(|e| format!("ERROR: Failed to send Signal check-in: {e}"))?;

    Ok(())
}

fn send_signal_activation_notice(signal: &SignalConfig, agent: &Agent) -> Result<(), String> {
    let body = json!({
        "number": signal.from_number,
        "recipients": [signal.operator_number],
        "message": ACTIVATION_NOTICE_MESSAGE,
        "notify_self": true,
    });

    signal_send(agent, signal, &body, SIGNAL_TIMEOUT, false)
        .map_err(|e| format!("ERROR: Failed to send Signal activation notice: {e}"))?;

    Ok(())
}

fn tokens_match(provided: &str, expected: &str) -> bool {
    if provided.len() != expected.len() {
        return false;
    }

    let mut diff = 0u8;
    for (a, b) in provided.bytes().zip(expected.bytes()) {
        diff |= a ^ b;
    }

    diff == 0
}

fn form_value(encoded: &[u8], name: &str) -> String {
    form_urlencoded::parse(encoded)
        .find(|(key, _)| key == name)
        .map_or_default(|(_, value)| value.into_owned())
}

async fn heartbeat<B>(
    request: Request<B>,
    state: &SwitchState,
    passphrase_hash: &str,
) -> Cow<'static, str>
where
    B: Body,
    B::Error: Into<Box<dyn Error + Send + Sync>>,
{
    let form = Limited::new(request.into_body(), MAX_FORM_BYTES)
        .collect()
        .await
        .map_or_default(Collected::to_bytes);
    if passphrase_matches(&form_value(&form, "passphrase"), passphrase_hash) {
        *lock(&state.last_opened_time) = Instant::now();
        log!("Heartbeat success.");
        return match FAILED_ATTEMPTS.swap(0, Ordering::Relaxed) {
            0 => Cow::Borrowed("OK"),
            failed => Cow::Owned(format!("OK. Failed attempts since last time: {failed}")),
        };
    }

    FAILED_ATTEMPTS.fetch_add(1, Ordering::Relaxed);
    log!("Heartbeat refused: valid link, wrong passphrase.");
    Cow::Borrowed("Failed")
}

fn health() -> (StatusCode, &'static str) {
    if CHECKIN_UNDELIVERED.load(Ordering::Relaxed) {
        (StatusCode::SERVICE_UNAVAILABLE, "Failed")
    } else {
        (StatusCode::OK, "OK")
    }
}

async fn respond<B>(
    request: Request<B>,
    state: &SwitchState,
    passphrase_hash: &str,
) -> Response<Full<Bytes>>
where
    B: Body,
    B::Error: Into<Box<dyn Error + Send + Sync>>,
{
    const TEXT: &str = "text/plain; charset=utf-8";

    let token = form_value(
        request.uri().query().unwrap_or_default().as_bytes(),
        "token",
    );
    let has_token = tokens_match(&token, &state.secret_token);
    let (status, content_type, body) = match (request.method(), request.uri().path()) {
        (&Method::GET | &Method::HEAD, "/health") => {
            let (status, body) = health();
            (status, TEXT, Cow::Borrowed(body))
        }
        (&Method::GET | &Method::HEAD, "/confirm") if has_token => (
            StatusCode::OK,
            "text/html; charset=utf-8",
            Cow::Borrowed(HEARTBEAT_FORM),
        ),
        (&Method::POST, "/confirm") if has_token => (
            StatusCode::OK,
            TEXT,
            heartbeat(request, state, passphrase_hash).await,
        ),
        _ => (StatusCode::NOT_FOUND, TEXT, Cow::Borrowed("")),
    };

    let mut response = Response::new(Full::new(Bytes::from(body.into_owned())));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn serve(listener: TcpListener, state: Arc<SwitchState>, passphrase_hash: Arc<str>) -> ! {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));

    loop {
        let slot = Arc::clone(&slots).acquire_owned().await.ok();
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => {
                if !matches!(
                    e.kind(),
                    ErrorKind::ConnectionRefused
                        | ErrorKind::ConnectionAborted
                        | ErrorKind::ConnectionReset
                ) {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }

                continue;
            }
        };
        let state = Arc::clone(&state);
        let passphrase_hash = Arc::clone(&passphrase_hash);

        tokio::spawn(async move {
            let _slot = slot;
            let service = service_fn(|request| async {
                Ok::<_, Infallible>(respond(request, &state, &passphrase_hash).await)
            });
            let connection = http1::Builder::new()
                .keep_alive(false)
                .serve_connection(TokioIo::new(stream), service);
            let _ = tokio::time::timeout(CONNECTION_TIMEOUT, connection).await;
        });
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        return (*message).to_string();
    }

    if let Some(message) = payload.downcast_ref::<String>() {
        return message.clone();
    }

    String::from("<non-string panic>")
}

fn attempt_delivery(what: &str, delivered: &mut bool, send: impl FnOnce() -> Result<(), String>) {
    if *delivered {
        return;
    }

    match catch_unwind(AssertUnwindSafe(send)) {
        Ok(Ok(())) => {
            *delivered = true;
            log!("{what} sent.");
        }
        Ok(Err(msg)) => log_err!("{msg}"),
        Err(payload) => log_err!(
            "ERROR: sending the {what} panicked: {}",
            panic_message(&*payload)
        ),
    }
}

fn run_guarded(name: &'static str, failures: &AtomicUsize, job: &impl Fn()) {
    const MAX_CONSECUTIVE_FAILURES: usize = 3;

    match catch_unwind(AssertUnwindSafe(job)) {
        Ok(()) => failures.store(0, Ordering::Relaxed),
        Err(payload) => {
            let count = failures.fetch_add(1, Ordering::Relaxed) + 1;
            log_err!(
                "ERROR: the {name} job panicked ({count} in a row): {}",
                panic_message(&*payload)
            );
            if count >= MAX_CONSECUTIVE_FAILURES && !ACTIVATED.load(Ordering::Relaxed) {
                log_err!(
                    "ERROR: the {name} panicked {MAX_CONSECUTIVE_FAILURES} times in a row; exiting for a supervisor restart."
                );
                exit(1);
            }
        }
    }
}

fn spawn_every(
    name: &'static str,
    failures: &'static AtomicUsize,
    interval: Duration,
    job: impl Fn() + Send + 'static,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        loop {
            thread::sleep(interval);
            run_guarded(name, failures, &job);
        }
    })
}

fn watch_thread(name: &'static str, handle: thread::JoinHandle<()>, delivers: bool) {
    thread::spawn(move || {
        if handle.join().is_ok() {
            return;
        }

        if ACTIVATED.load(Ordering::Relaxed) && !delivers {
            log_err!(
                "ERROR: the {name} thread died; staying up so the activation deliveries finish."
            );
            return;
        }

        log_err!(
            "ERROR: the {name} thread died; the switch is impaired, exiting for a supervisor restart."
        );
        exit(1);
    });
}

fn checkin_wait(checkin_time: Duration, since_epoch: Duration) -> Duration {
    const DAY: Duration = Duration::from_secs(SECS_PER_DAY);

    let since_midnight = Duration::new(
        since_epoch.as_secs() % SECS_PER_DAY,
        since_epoch.subsec_nanos(),
    );
    match checkin_time.checked_sub(since_midnight) {
        Some(wait) if !wait.is_zero() => wait,
        _ => (checkin_time + DAY).saturating_sub(since_midnight),
    }
}

fn spawn_now_and_every_days_at(
    name: &'static str,
    failures: &'static AtomicUsize,
    checkin_interval_days: u64,
    checkin_time: Duration,
    job: impl Fn() + Send + 'static,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        run_guarded(name, failures, &job);
        loop {
            for _ in 0..checkin_interval_days {
                let since_epoch = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default();
                thread::sleep(checkin_wait(checkin_time, since_epoch));
            }

            run_guarded(name, failures, &job);
        }
    })
}

fn scheduled_checkin(
    config: &Config,
    checkin: &CheckinState,
    send_signal: impl Fn(&SignalConfig) -> Result<(), String>,
    send_email: impl Fn(&EmailConfig) -> Result<(), String>,
) {
    if let Some(signal) = config.signal.as_ref() {
        log!("Sending Signal check in.");
        let sent = send_or_arm_retry(&mut lock(&checkin.pending), || send_signal(signal));
        match sent {
            Ok(()) => {
                *lock(&checkin.signal_cycle) = Some(Instant::now());
                *lock(&checkin.pending) = false;
                CHECKIN_UNDELIVERED.store(false, Ordering::Relaxed);
                log!("Signal check in sent.");
                return;
            }
            Err(msg) => {
                log_err!("{msg}");
                *lock(&checkin.signal_cycle) = None;
            }
        }
    }

    if let Some(email) = config.email.as_ref() {
        send_checkin_email_and_arm_retry(&checkin.pending, || send_email(email));
    } else {
        *lock(&checkin.pending) = true;
        CHECKIN_UNDELIVERED.store(true, Ordering::Relaxed);
    }
}

fn retry_checkin(
    config: &Config,
    state: &SwitchState,
    checkin: &CheckinState,
    send_signal: impl Fn(&SignalConfig) -> Result<(), String>,
    send_email: impl Fn(&EmailConfig) -> Result<(), String>,
) {
    let mut pending = lock(&checkin.pending);
    if *pending {
        let result = match (config.email.as_ref(), config.signal.as_ref()) {
            (Some(email), _) => {
                log!("Retrying check in email.");
                send_or_arm_retry(&mut pending, || send_email(email))
            }
            (None, Some(signal)) => {
                log!("Retrying Signal check in.");
                send_or_arm_retry(&mut pending, || send_signal(signal))
            }
            (None, None) => return,
        };
        match result {
            Ok(()) => *pending = false,
            Err(msg) => log_err!("{msg}"),
        }

        CHECKIN_UNDELIVERED.store(*pending, Ordering::Relaxed);
        return;
    }

    drop(pending);

    let Some(email) = config.email.as_ref() else {
        return;
    };

    let fallback_due = {
        let mut cycle = lock(&checkin.signal_cycle);
        let due = cycle.is_some_and(|sent_at| {
            sent_at.elapsed().as_secs() / 3600 >= config.signal_checkin_fallback_hours
                && *lock(&state.last_opened_time) <= sent_at
        });
        if due {
            *cycle = None;
        }

        due
    };

    if fallback_due {
        log!("No heartbeat since the Signal check in; falling back to email.");
        send_checkin_email_and_arm_retry(&checkin.pending, || send_email(email));
    }
}

fn spawn_checkin_schedulers(
    config: &Config,
    agent: &Agent,
    signal_agent: &Agent,
    state: &Arc<SwitchState>,
) {
    let checkin = Arc::new(CheckinState::default());

    let handle = {
        let (config, agent, signal_agent) = (config.clone(), agent.clone(), signal_agent.clone());
        let (state, checkin) = (Arc::clone(state), Arc::clone(&checkin));
        spawn_now_and_every_days_at(
            "check-in scheduler",
            &CHECKIN_FAILURES,
            config.checkin_interval_days,
            config.checkin_time,
            move || {
                scheduled_checkin(
                    &config,
                    &checkin,
                    |signal| send_signal_checkin(signal, &agent, &signal_agent, &state, &config),
                    |email| send_checkin_email(email, &state, &config, &agent),
                );
            },
        )
    };
    watch_thread("check-in scheduler", handle, false);

    let (config, agent, signal_agent) = (config.clone(), agent.clone(), signal_agent.clone());
    let state = Arc::clone(state);
    let handle = spawn_every(
        "check-in retry scheduler",
        &RETRY_FAILURES,
        Duration::from_mins(15),
        move || {
            retry_checkin(
                &config,
                &state,
                &checkin,
                |signal| send_signal_checkin(signal, &agent, &signal_agent, &state, &config),
                |email| send_checkin_email(email, &state, &config, &agent),
            );
        },
    );
    watch_thread("check-in retry scheduler", handle, false);
}

fn activate_if_due(state: &SwitchState, threshold_days: u64) -> bool {
    if lock(&state.activated_at).is_some() {
        return true;
    }

    let threshold_reached =
        lock(&state.last_opened_time).elapsed().as_secs() / SECS_PER_DAY >= threshold_days;
    if threshold_reached {
        *lock(&state.activated_at) = Some(SystemTime::now());
        ACTIVATED.store(true, Ordering::Relaxed);
        log!("Dead mans switch activated!");
    }

    threshold_reached
}

fn spawn_activation_scheduler(
    config: &Config,
    signal_agent: &Agent,
    state: &Arc<SwitchState>,
    payload_filename: String,
    payload: Vec<u8>,
) {
    let config = config.clone();
    let signal_agent = signal_agent.clone();
    let state = Arc::clone(state);

    let delivered = Mutex::new(vec![
        false;
        config
            .email
            .as_ref()
            .map_or(0, |email| email.recipients.len())
    ]);
    let email_notice_sent = Mutex::new(false);
    let signal_notice_sent = Mutex::new(false);
    let signal_delivered = Mutex::new(vec![
        false;
        config
            .signal
            .as_ref()
            .map_or(0, |signal| signal.recipients.len())
    ]);

    let handle = spawn_every(
        "activation scheduler",
        &ACTIVATION_FAILURES,
        Duration::from_hours(1),
        move || {
            if !activate_if_due(&state, config.activation_threshold_days) {
                return;
            }

            if let Some(signal) = config.signal.as_ref() {
                attempt_delivery(
                    "Signal activation notice",
                    &mut lock(&signal_notice_sent),
                    || send_signal_activation_notice(signal, &signal_agent),
                );
                let mut delivered = lock(&signal_delivered);
                for (recipient, is_delivered) in signal.recipients.iter().zip(delivered.iter_mut())
                {
                    attempt_delivery(
                        &format!("Signal activation payload for {recipient}"),
                        is_delivered,
                        || {
                            send_signal_payload(
                                signal,
                                &signal_agent,
                                &payload_filename,
                                &payload,
                                recipient,
                            )
                        },
                    );
                }
            }

            if let Some(email) = config.email.as_ref() {
                attempt_delivery(
                    "Email activation notice",
                    &mut lock(&email_notice_sent),
                    || send_activation_notice(email),
                );
                let mut delivery = lock(&delivered);
                for (recipient, is_delivered) in email.recipients.iter().zip(delivery.iter_mut()) {
                    attempt_delivery(
                        &format!("Email activation payload for {recipient}"),
                        is_delivered,
                        || send_email_payload(email, &payload_filename, &payload, recipient),
                    );
                }
            }
        },
    );
    watch_thread("activation scheduler", handle, true);
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() != 2 {
        log_err!("ERROR: Expected exactly one argument, the payload file.");
        print_help();
        exit(1);
    }

    if matches!(args[1].as_str(), "--help" | "-h") {
        print_help();
        return;
    }

    let data_filename = args[1].clone();

    let payload = read_payload(&data_filename);

    let payload_filename = payload_attachment_name(&data_filename);

    let (config, passphrase_hash) = Config::from_env()
        .and_then(|config| {
            let hash = parse_passphrase_hash(trimmed_env("SS_HEARTBEAT_PASSPHRASE_HASH"))?;
            Ok((config, hash))
        })
        .unwrap_or_else(|msg| {
            log_err!("{msg}");
            exit(1);
        });

    log!(
        "Delivery mode: {}.",
        match (&config.email, &config.signal) {
            (Some(_), Some(_)) => "Signal with email fallback",
            (None, Some(_)) => "Signal only",
            _ => "email only",
        }
    );
    let checkin_minutes = config.checkin_time.as_secs() / 60;
    log!(
        "Activation threshold: {} days. Check-in: every {} days at {:02}:{:02} UTC. Heartbeat link base: {}.",
        config.activation_threshold_days,
        config.checkin_interval_days,
        checkin_minutes / 60,
        checkin_minutes % 60,
        config.public_url
    );

    let agent = ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            // CNBC rejects requests that don't look like a browser.
            .user_agent("Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0")
            .timeout_per_call(Some(Duration::from_secs(5)))
            .https_only(true)
            .build(),
    );

    let signal_agent = ureq::Agent::new_with_defaults();

    // 43 alphanumeric chars: ~256 bits of entropy.
    let secret_token: String = rand::rng()
        .sample_iter(Alphanumeric)
        .take(43)
        .map(char::from)
        .collect();

    let shared_state = Arc::new(SwitchState {
        last_opened_time: Mutex::new(Instant::now()),
        activated_at: Mutex::new(None),
        secret_token,
    });

    let listener = TcpListener::bind(config.listen_addr)
        .await
        .unwrap_or_else(|e| {
            log_err!("ERROR: Failed to bind on {}: {e}", config.listen_addr);
            exit(1);
        });
    log!("Running sovereignswitch on {}", config.listen_addr);

    log!("Starting scheduler in background thread.");
    spawn_checkin_schedulers(&config, &agent, &signal_agent, &shared_state);
    spawn_activation_scheduler(
        &config,
        &signal_agent,
        &shared_state,
        payload_filename,
        payload,
    );

    serve(listener, shared_state, Arc::from(passphrase_hash)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::{Read as _, Write as _};

    fn test_config() -> Config {
        Config {
            activation_threshold_days: 7,
            checkin_interval_days: 1,
            checkin_time: Duration::ZERO,
            warning_window_days: 2,
            listen_addr: SocketAddr::from(([127, 0, 0, 1], 6969)),
            public_url: String::from("http://localhost:6969"),
            signal_checkin_fallback_hours: 2,
            briefing: BriefingConfig {
                sections: Vec::new(),
                tickers: Vec::new(),
            },
            email: None,
            signal: None,
        }
    }

    fn hours_ago(hours: u64) -> Instant {
        let Some(instant) = Instant::now().checked_sub(Duration::from_hours(hours)) else {
            panic!("monotonic clock should reach {hours} hours back");
        };
        instant
    }

    fn days_ago(days: u64) -> Instant {
        hours_ago(24 * days)
    }

    static CHECKIN_UNDELIVERED_TESTS: Mutex<()> = Mutex::new(());

    const GROUP: &str = "group.WVdGaFlXRmhZV0ZoWVdGaFlXRmhZV0ZoWVdGaFlXRmhZV0ZoWVdGaFlXRT0=";

    fn switch_last_opened(last_opened: Instant) -> SwitchState {
        SwitchState {
            last_opened_time: Mutex::new(last_opened),
            activated_at: Mutex::new(None),
            secret_token: String::from("secret"),
        }
    }

    fn channels(signal: bool, email: bool) -> Config {
        let signal_config = build_signal_config(
            Some(String::from("http://localhost:9922")),
            Some(String::from("+15551234567")),
            Some(String::from("+15559876543")),
            None,
            None,
            None,
        );
        let email_config = email_config_from(
            Some("sender@example.com"),
            Some("r1@example.com"),
            Some("pw"),
            None,
        );
        Config {
            signal: signal_config.ok().flatten().filter(|_| signal),
            email: email_config.ok().flatten().filter(|_| email),
            ..test_config()
        }
    }

    fn send<T>(
        sent: &RefCell<Vec<&'static str>>,
        channel: &'static str,
        works: bool,
    ) -> impl Fn(&T) -> Result<(), String> {
        move |_| {
            sent.borrow_mut().push(channel);
            if works {
                Ok(())
            } else {
                Err(format!("{channel} is down"))
            }
        }
    }

    #[test]
    fn activation_fires_at_the_threshold_and_is_one_way() {
        let state = switch_last_opened(days_ago(7) + Duration::from_mins(10));

        assert!(!activate_if_due(&state, 7), "ten minutes short of 7 days");
        assert!(lock(&state.activated_at).is_none());

        *lock(&state.last_opened_time) = days_ago(7);
        assert!(activate_if_due(&state, 7));
        assert!(lock(&state.activated_at).is_some());

        *lock(&state.last_opened_time) = Instant::now();
        assert!(
            activate_if_due(&state, 7),
            "a heartbeat after activation must not stop delivery"
        );
    }

    #[test]
    fn failed_signal_checkin_goes_to_email_at_once_and_is_retried_by_email() {
        let _serial = lock(&CHECKIN_UNDELIVERED_TESTS);
        let config = channels(true, true);
        let state = switch_last_opened(days_ago(1));
        let checkin = CheckinState::default();
        let sent = RefCell::new(Vec::new());

        scheduled_checkin(
            &config,
            &checkin,
            send(&sent, "signal", false),
            send(&sent, "email", false),
        );
        assert_eq!(*sent.borrow(), ["signal", "email"]);
        assert_eq!(health().0, StatusCode::SERVICE_UNAVAILABLE);

        let retry = || {
            retry_checkin(
                &config,
                &state,
                &checkin,
                send(&sent, "signal", true),
                send(&sent, "email", true),
            );
        };
        retry();
        assert_eq!(*sent.borrow(), ["signal", "email", "email"]);
        assert_eq!(health().0, StatusCode::OK);

        retry();
        assert_eq!(
            sent.borrow().len(),
            3,
            "a delivered check-in must not be sent again"
        );
    }

    #[test]
    fn signal_only_checkin_is_retried_over_signal() {
        let _serial = lock(&CHECKIN_UNDELIVERED_TESTS);
        let config = channels(true, false);
        let state = switch_last_opened(days_ago(1));
        let checkin = CheckinState::default();
        let sent = RefCell::new(Vec::new());

        scheduled_checkin(
            &config,
            &checkin,
            send(&sent, "signal", false),
            send(&sent, "email", true),
        );
        assert_eq!(health().0, StatusCode::SERVICE_UNAVAILABLE);

        retry_checkin(
            &config,
            &state,
            &checkin,
            send(&sent, "signal", true),
            send(&sent, "email", true),
        );
        assert_eq!(*sent.borrow(), ["signal", "signal"]);
        assert_eq!(health().0, StatusCode::OK);
    }

    #[test]
    fn panicking_checkin_send_is_retried_and_reported_by_health() {
        let _serial = lock(&CHECKIN_UNDELIVERED_TESTS);
        let config = channels(true, true);
        let state = switch_last_opened(days_ago(1));
        let checkin = CheckinState::default();
        let sent = RefCell::new(Vec::new());

        let job = catch_unwind(AssertUnwindSafe(|| {
            scheduled_checkin(
                &config,
                &checkin,
                |_| panic!("boom"),
                send(&sent, "email", true),
            );
        }));
        assert!(job.is_err(), "the panic must still reach the job's guard");
        assert_eq!(health().0, StatusCode::SERVICE_UNAVAILABLE);

        retry_checkin(
            &config,
            &state,
            &checkin,
            send(&sent, "signal", true),
            send(&sent, "email", true),
        );
        assert_eq!(*sent.borrow(), ["email"]);
        assert_eq!(health().0, StatusCode::OK);
    }

    #[test]
    fn email_fallback_follows_only_an_unanswered_signal_checkin() {
        let _serial = lock(&CHECKIN_UNDELIVERED_TESTS);
        let config = channels(true, true);
        let sent = RefCell::new(Vec::new());
        let retry = |checkin_sent: Instant, last_heartbeat: Instant| {
            let checkin = CheckinState {
                signal_cycle: Mutex::new(Some(checkin_sent)),
                ..CheckinState::default()
            };
            let state = switch_last_opened(last_heartbeat);
            for _ in 0..2 {
                retry_checkin(
                    &config,
                    &state,
                    &checkin,
                    send(&sent, "signal", true),
                    send(&sent, "email", true),
                );
            }
        };

        retry(hours_ago(1), days_ago(1));
        assert!(sent.borrow().is_empty(), "the 2 hours are not up yet");

        retry(hours_ago(3), hours_ago(1));
        assert!(sent.borrow().is_empty(), "the check-in was answered");

        retry(hours_ago(3), days_ago(1));
        assert_eq!(*sent.borrow(), ["email"], "once per cycle, over two ticks");
    }

    #[test]
    fn html_escape_escapes_injection_characters() {
        assert_eq!(
            html_escape("<script>alert(\"x\")</script> & 'done'"),
            "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; &amp; &#39;done&#39;"
        );
    }

    #[test]
    fn with_commas_groups_thousands() {
        assert_eq!(with_commas(46888.824, 2), "46,888.82");
        assert_eq!(with_commas(1_234_567.5, 0), "1,234,568");
        assert_eq!(with_commas(999.999, 2), "1,000.00");
        assert_eq!(with_commas(0.000_012_3, 8), "0.00001230");
    }

    #[test]
    fn quote_amount_reads_price_and_currency() {
        let quote = |meta: &str| {
            quote_amount(&format!(
                r#"{{"chart":{{"result":[{{"meta":{meta}}}],"error":null}}}}"#
            ))
        };

        assert_eq!(
            quote(r#"{"currency":"USD","regularMarketPrice":46888.824,"priceHint":2}"#),
            Some(String::from("$46,888.82"))
        );
        assert_eq!(
            quote(r#"{"currency":"EUR","regularMarketPrice":98.5}"#),
            Some(String::from("98.50 EUR"))
        );
        assert_eq!(
            quote(r#"{"currency":"USD","regularMarketPrice":0.0000123,"priceHint":8}"#),
            Some(String::from("$0.00001230"))
        );
        assert_eq!(
            quote(r#"{"currency":"USD","regularMarketPrice":-1037.63,"priceHint":2}"#),
            Some(String::from("-$1,037.63"))
        );
        assert_eq!(
            quote(
                r#"{"currency":"USD","instrumentType":"CURRENCY","regularMarketPrice":1.05342,"priceHint":4}"#
            ),
            Some(String::from("1.0534"))
        );
        assert_eq!(
            quote(
                r#"{"currency":"USD","instrumentType":"INDEX","regularMarketPrice":6012.34,"priceHint":2}"#
            ),
            Some(String::from("6,012.34"))
        );
        assert_eq!(quote(r#"{"currency":"USD"}"#), None);
        assert_eq!(
            quote_amount(r#"{"chart":{"result":null,"error":{"code":"Not Found"}}}"#),
            None
        );
    }

    #[test]
    fn briefing_sections_and_tickers_are_checked_at_startup() {
        assert_eq!(
            parse_briefing_sections("HN, prices"),
            Some(vec![BriefingSource::HackerNews, BriefingSource::Prices])
        );
        assert_eq!(parse_briefing_sections("None,"), Some(Vec::new()));
        assert_eq!(parse_briefing_sections("prices,weather"), None);
        assert_eq!(parse_briefing_sections("prices,none"), None);
        assert_eq!(parse_briefing_sections("hn,prices,HN"), None);
        assert_eq!(parse_briefing_sections(","), None);

        assert_eq!(
            parse_briefing_tickers("Gold: GC=F, AAPL,M&M.NS"),
            Some(vec![
                (String::from("Gold"), String::from("GC=F")),
                (String::from("AAPL"), String::from("AAPL")),
                (String::from("M&M.NS"), String::from("M&M.NS")),
            ])
        );
        assert_eq!(parse_briefing_tickers("Gold:"), None);
        assert_eq!(parse_briefing_tickers(":GC=F"), None);
        assert_eq!(parse_briefing_tickers("Gold:GC =F"), None);
        assert!(parse_briefing_tickers(&["AAPL"; MAX_BRIEFING_TICKERS].join(",")).is_some());
        assert_eq!(
            parse_briefing_tickers(&["AAPL"; MAX_BRIEFING_TICKERS + 1].join(",")),
            None
        );
    }

    fn request(method: Method, uri: &'static str, form: &str) -> Request<Full<Bytes>> {
        let mut request = Request::new(Full::new(Bytes::from(form.to_owned())));
        *request.method_mut() = method;
        *request.uri_mut() = hyper::Uri::from_static(uri);
        request
    }

    #[tokio::test]
    async fn heartbeat_needs_the_token_and_the_passphrase() {
        const LINK: &str = "/confirm?token=secret";
        const RIGHT: &str = "passphrase=correct+horse+battery";

        let opened = days_ago(1);
        let state = SwitchState {
            last_opened_time: Mutex::new(opened),
            activated_at: Mutex::new(None),
            secret_token: String::from("secret"),
        };
        let hash = sha256_hex("correct horse battery");
        let reply = async |method: Method, uri: &'static str, form: &str| {
            let response = respond(request(method, uri, form), &state, &hash).await;
            assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
            response
                .into_body()
                .collect()
                .await
                .map_or_default(Collected::to_bytes)
        };

        for method in [Method::GET, Method::POST] {
            let stranger = respond(
                request(method, "/confirm?token=wrong", RIGHT),
                &state,
                &hash,
            )
            .await;
            assert_eq!(stranger.status(), StatusCode::NOT_FOUND);
            assert!(
                stranger.body().is_end_stream(),
                "neither the form nor a reply without the token"
            );
        }

        let wrong_passphrase = reply(Method::POST, LINK, "passphrase=wrong+horse+battery").await;
        assert_eq!(wrong_passphrase, "Failed");
        let oversized = format!("{RIGHT}&pad={}", "x".repeat(MAX_FORM_BYTES));
        assert_eq!(reply(Method::POST, LINK, &oversized).await, "Failed");
        assert_eq!(reply(Method::GET, LINK, RIGHT).await, HEARTBEAT_FORM);
        assert_eq!(*lock(&state.last_opened_time), opened);

        let padded = "passphrase=+correct+horse+battery+";
        assert_eq!(
            reply(Method::POST, LINK, padded).await,
            "OK. Failed attempts since last time: 2",
            "the two wrong passphrases sent with the token, not the wrong token"
        );
        assert!(*lock(&state.last_opened_time) > opened);
        assert_eq!(reply(Method::POST, LINK, RIGHT).await, "OK");
    }

    #[test]
    fn passphrase_hash_is_a_sha256_that_only_a_long_passphrase_matches() {
        const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_hex("abc"), ABC, "must agree with sha256sum");

        assert!(parse_passphrase_hash(None).is_err());
        assert!(parse_passphrase_hash(Some(String::from("not a hash"))).is_err());
        assert!(
            parse_passphrase_hash(Some(format!("{ABC}  -"))).is_err(),
            "the file name column of sha256sum must stop startup"
        );
        assert_eq!(
            parse_passphrase_hash(Some(ABC.to_ascii_uppercase())),
            Ok(String::from(ABC))
        );

        assert!(passphrase_matches(
            "sixteen chars!!!",
            &sha256_hex("sixteen chars!!!")
        ));
        assert!(
            !passphrase_matches("fifteen chars!!", &sha256_hex("fifteen chars!!")),
            "a passphrase under 16 characters must never match"
        );
    }

    #[test]
    fn health_reports_an_undelivered_checkin() {
        let _serial = lock(&CHECKIN_UNDELIVERED_TESTS);
        assert_eq!(health(), (StatusCode::OK, "OK"));

        CHECKIN_UNDELIVERED.store(true, Ordering::Relaxed);
        assert_eq!(health(), (StatusCode::SERVICE_UNAVAILABLE, "Failed"));

        CHECKIN_UNDELIVERED.store(false, Ordering::Relaxed);
        assert_eq!(health(), (StatusCode::OK, "OK"));
    }

    #[test]
    fn tokens_match_requires_identical_length_and_content() {
        assert!(tokens_match("secret", "secret"));
        assert!(tokens_match("", ""));
        assert!(!tokens_match("sec", "secret"));
        assert!(!tokens_match("secretx", "secret"));
        assert!(!tokens_match("secret", "secreT"));
    }

    #[test]
    fn lock_recovers_state_from_a_poisoned_mutex() {
        let mutex = Arc::new(Mutex::new(42));
        let worker = {
            let mutex = Arc::clone(&mutex);
            thread::spawn(move || {
                if let Ok(_guard) = mutex.lock() {
                    panic!("poison the mutex");
                }
            })
        };

        assert!(worker.join().is_err());
        assert_eq!(*lock(&mutex), 42);
    }

    #[test]
    fn run_guarded_counts_consecutive_panics_and_clears_on_success() {
        let failures = AtomicUsize::new(0);
        let panicked = AtomicBool::new(false);
        let job = || {
            assert!(panicked.swap(true, Ordering::Relaxed), "boom");
        };

        run_guarded("test", &failures, &job);
        assert_eq!(failures.load(Ordering::Relaxed), 1);

        run_guarded("test", &failures, &job);
        assert_eq!(failures.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn run_guarded_keeps_the_process_up_after_activation() {
        let failures = AtomicUsize::new(0);
        assert!(activate_if_due(&switch_last_opened(days_ago(7)), 7));

        for _ in 0..3 {
            run_guarded("test", &failures, &|| panic!("boom"));
        }

        assert_eq!(failures.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn attempt_delivery_contains_a_panic_and_sends_only_once() {
        let mut sent = false;

        attempt_delivery("test", &mut sent, || panic!("boom"));
        assert!(!sent, "a panicking send must stay pending");

        attempt_delivery("test", &mut sent, || Err(String::from("failed")));
        assert!(!sent, "a failed send must stay pending");

        attempt_delivery("test", &mut sent, || Ok(()));
        assert!(sent);

        attempt_delivery("test", &mut sent, || panic!("must not send twice"));
    }

    #[test]
    fn is_safe_link_accepts_only_http_and_https() {
        assert!(is_safe_link("https://example.com/x"));
        assert!(is_safe_link("http://example.com"));
        assert!(is_safe_link("HTTPS://EXAMPLE.COM"));
        assert!(!is_safe_link("javascript:alert(1)"));
        assert!(!is_safe_link("data:text/html,<script>"));
        assert!(!is_safe_link("//evil.example.com"));
        assert!(!is_safe_link(""));
    }

    #[test]
    fn plain_http_is_flagged_only_when_it_leaves_this_machine() {
        assert!(is_plain_http_to_another_host("http://bridge.example.com"));
        assert!(is_plain_http_to_another_host("http://192.168.1.5:6969"));
        assert!(is_plain_http_to_another_host("HTTP://signal-api:8080"));

        assert!(!is_plain_http_to_another_host("https://bridge.example.com"));
        assert!(!is_plain_http_to_another_host("http://localhost:9922"));
        assert!(!is_plain_http_to_another_host("http://127.0.0.1:9922"));
        assert!(!is_plain_http_to_another_host("http://[::1]:9922"));
    }

    #[test]
    fn signal_safe_filename_replaces_unsafe_characters() {
        assert_eq!(signal_safe_filename("secret.gpg"), "secret.gpg");
        assert_eq!(
            signal_safe_filename("sec\"ret;name.gpg"),
            "sec_ret_name.gpg"
        );
        assert_eq!(signal_safe_filename("a b/c\\d.txt"), "a_b_c_d.txt");
    }

    #[test]
    fn status_block_shows_countdown_without_banner_outside_warning_window() {
        let state = SwitchState {
            last_opened_time: Mutex::new(days_ago(3)),
            activated_at: Mutex::new(None),
            secret_token: String::from("secret"),
        };
        let block = status_block_html(&state, &test_config());

        assert!(block.contains("Days remaining: 3"));
        assert!(!block.contains("WARNING"));
    }

    #[test]
    fn status_block_shows_warning_banner_inside_warning_window() {
        let state = SwitchState {
            last_opened_time: Mutex::new(days_ago(4)),
            activated_at: Mutex::new(None),
            secret_token: String::from("secret"),
        };
        let block = status_block_html(&state, &test_config());

        assert!(block.contains("WARNING"));
        assert!(block.contains("2 days remaining"));
        assert!(block.contains("Days remaining: 2"));
    }

    #[test]
    fn status_block_marks_the_last_check_in_when_under_a_day_remains() {
        let state = SwitchState {
            last_opened_time: Mutex::new(days_ago(7) + Duration::from_mins(10)),
            activated_at: Mutex::new(None),
            secret_token: String::from("secret"),
        };
        let block = status_block_html(&state, &test_config());

        assert!(block.contains("less than 24 hours"));
        assert!(block.contains("last check-in"));
        assert!(block.contains("Days remaining: 0"));
        assert!(block.contains("Deadline: "));
    }

    #[test]
    fn status_block_marks_the_last_check_in_of_a_longer_interval_outside_the_warning_window() {
        let config = Config {
            activation_threshold_days: 10,
            checkin_interval_days: 7,
            ..test_config()
        };

        let block = status_block_html(&switch_last_opened(days_ago(5)), &config);
        assert!(block.contains("WARNING: 4 days remaining. This is the last check-in."));

        let block = status_block_html(&switch_last_opened(days_ago(2)), &config);
        assert!(!block.contains("WARNING"));
    }

    #[test]
    fn status_block_shows_activated_banner_instead_of_countdown() {
        let state = SwitchState {
            last_opened_time: Mutex::new(days_ago(9)),
            activated_at: Mutex::new(Some(SystemTime::now())),
            secret_token: String::from("secret"),
        };
        let block = status_block_html(&state, &test_config());

        assert!(block.contains("ACTIVATED at "));
        assert!(!block.contains("Days remaining"));
    }

    #[test]
    fn rss_headlines_returns_top_three_with_decoded_entities() {
        let xml = r#"<?xml version="1.0"?>
<rss version="2.0"><channel>
<item><title><![CDATA[CDATA & <raw>]]></title><link>https://example.com/1</link></item>
<item><title>Second &lt;story&gt;</title><link>https://example.com/2</link></item>
<item><title>Third &amp; fourth</title><link>https://example.com/3?a=1&amp;b=2</link></item>
<item><title>Fourth</title><link>https://example.com/4</link></item>
</channel></rss>"#;
        assert_eq!(
            rss_headlines(xml),
            vec![
                (
                    "CDATA & <raw>".to_string(),
                    "https://example.com/1".to_string()
                ),
                (
                    "Second <story>".to_string(),
                    "https://example.com/2".to_string()
                ),
                (
                    "Third & fourth".to_string(),
                    "https://example.com/3?a=1&b=2".to_string()
                ),
            ]
        );
    }

    #[test]
    fn signal_request_body_matches_bridge_contract() {
        let signal = SignalConfig {
            api_url: String::from("http://localhost:9922"),
            from_number: String::from("+15551234567"),
            operator_number: String::from("+15551234567"),
            recipients: vec![String::from("+15559876543"), String::from("group.abc123")],
            api_auth: None,
        };

        assert_eq!(
            signal_request_body(
                &signal,
                "secret.gpg",
                &[1, 2, 3],
                &["+15559876543", "group.abc123"],
            ),
            json!({
                "number": "+15551234567",
                "recipients": ["+15559876543", "group.abc123"],
                "message": "This file is being delivered to you as arranged.",
                "base64_attachments": [
                    "data:application/octet-stream;filename=\"secret.gpg\";base64,AQID"
                ],
            })
        );
    }

    #[test]
    fn signal_config_needs_all_three_variables() {
        let complete = build_signal_config(
            Some(String::from("http://localhost:9922")),
            Some(String::from("+15551234567")),
            Some(format!(" +15559876543 , {GROUP} , ")),
            None,
            None,
            None,
        );
        let Ok(Some(complete)) = complete else {
            panic!("all three variables set should enable Signal delivery");
        };
        assert_eq!(complete.api_url, "http://localhost:9922");
        assert_eq!(complete.from_number, "+15551234567");
        assert_eq!(
            complete.operator_number,
            String::from("+15551234567"),
            "operator number should default to the from number"
        );
        assert_eq!(
            complete.recipients,
            vec![String::from("+15559876543"), String::from(GROUP)]
        );
        assert_eq!(complete.api_auth, None);

        let Ok(Some(with_operator)) = build_signal_config(
            Some(String::from("http://localhost:9922")),
            Some(String::from("+15551234567")),
            Some(String::from("+15559876543")),
            Some(String::from("+15550000000")),
            None,
            None,
        ) else {
            panic!("operator number set with the other three should enable Signal delivery");
        };
        assert_eq!(with_operator.operator_number, String::from("+15550000000"));

        assert!(
            build_signal_config(
                Some(String::from("http://localhost:9922")),
                None,
                Some(String::from("+15559876543")),
                None,
                None,
                None,
            )
            .is_err()
        );

        assert!(matches!(
            build_signal_config(None, None, None, None, None, None),
            Ok(None)
        ));

        assert!(
            build_signal_config(
                Some(String::from("localhost:9922")),
                Some(String::from("+15551234567")),
                Some(String::from("+15559876543")),
                None,
                None,
                None,
            )
            .is_err(),
            "a bridge URL without http:// or https:// must stop startup"
        );

        assert!(
            build_signal_config(
                Some(String::from("http://localhost:9922")),
                Some(String::from("+15551234567")),
                Some(String::from(" , ")),
                None,
                None,
                None,
            )
            .is_err()
        );
    }

    #[test]
    fn signal_numbers_and_recipients_are_checked_at_startup() {
        let config = |from: &str, recipients: &str, operator: Option<&str>| {
            build_signal_config(
                Some(String::from("http://localhost:9922")),
                Some(from.to_owned()),
                Some(recipients.to_owned()),
                operator.map(String::from),
                None,
                None,
            )
        };
        let from = "+15551234567";

        assert!(config(from, &format!("+15559876543,{GROUP}"), Some("+15550000000")).is_ok());
        assert!(
            config(from, "+15559876543,15559876543", None).is_err(),
            "a recipient number without its + must stop startup"
        );
        assert!(config(from, "+1555", None).is_err());
        assert!(config(from, "+1555 987 6543", None).is_err());
        assert!(config(from, "group.", None).is_err());
        assert!(
            config(from, &GROUP[..GROUP.len() - 4], None).is_err(),
            "a group ID cut short when copied must stop startup"
        );
        assert!(config("15551234567", "+15559876543", None).is_err());
        assert!(config(from, "+15559876543", Some("15550000000")).is_err());
    }

    fn email_config_from(
        sender: Option<&str>,
        recipients: Option<&str>,
        password: Option<&str>,
        operator: Option<&str>,
    ) -> Result<Option<EmailConfig>, String> {
        build_email_config(
            sender.map(String::from),
            recipients.map(String::from),
            password.map(String::from),
            operator.map(String::from),
            String::from("smtp.gmail.com"),
            465,
        )
    }

    #[test]
    fn smtp_host_must_be_a_bare_host_name() {
        assert_eq!(
            parse_smtp_host("smtp.gmail.com"),
            Some(String::from("smtp.gmail.com"))
        );
        assert_eq!(parse_smtp_host("smtp.gmail.com:465"), None);
        assert_eq!(parse_smtp_host("https://smtp.gmail.com"), None);
        assert_eq!(parse_smtp_host("smtp gmail.com"), None);
    }

    #[test]
    fn email_operator_can_differ_from_the_sender() {
        let Ok(Some(with_operator)) = email_config_from(
            Some("sender@example.com"),
            Some("r1@example.com"),
            Some("pw"),
            Some("operator@example.com"),
        ) else {
            panic!("operator set with the email group should enable email delivery");
        };
        assert_eq!(with_operator.sender.email.to_string(), "sender@example.com");
        assert_eq!(
            with_operator.operator.email.to_string(),
            "operator@example.com"
        );

        assert!(
            email_config_from(
                Some("sender@example.com"),
                Some("r1@example.com"),
                Some("pw"),
                Some("not-an-email"),
            )
            .is_err()
        );
    }

    #[test]
    fn email_config_needs_all_three_variables() {
        let Ok(Some(complete)) = email_config_from(
            Some("sender@example.com"),
            Some(" r1@example.com , r2@example.com , "),
            Some("app password"),
            None,
        ) else {
            panic!("all three variables set should enable email delivery");
        };
        assert_eq!(complete.sender.email.to_string(), "sender@example.com");
        assert_eq!(
            complete.operator.email.to_string(),
            "sender@example.com",
            "operator should default to the sender"
        );
        assert_eq!(
            complete
                .recipients
                .iter()
                .map(|recipient| recipient.email.to_string())
                .collect::<Vec<String>>(),
            vec!["r1@example.com", "r2@example.com"]
        );
        assert_eq!(complete.password, "app password");

        assert!(matches!(
            email_config_from(None, None, None, None),
            Ok(None)
        ));

        let sender = Some("sender@example.com");
        let recipient = Some("r1@example.com");
        assert!(email_config_from(sender, recipient, None, None).is_err());
        assert!(email_config_from(None, None, Some("app password"), None).is_err());
        assert!(email_config_from(sender, Some(" , "), Some("pw"), None).is_err());

        assert!(email_config_from(Some("not-an-email"), recipient, Some("pw"), None).is_err());
        assert!(email_config_from(sender, Some("not-an-email"), Some("pw"), None).is_err());
    }

    #[test]
    fn unknown_variables_flags_misspelled_ss_names_only() {
        let names = ["SS_ACTIVATION_THRESHOLD", "SS_ACTIVATON_THRESHOLD", "PATH"];
        assert_eq!(
            unknown_variables(names.into_iter().map(String::from)),
            vec!["SS_ACTIVATON_THRESHOLD"]
        );
    }

    #[test]
    fn signal_auth_requires_both_credentials() {
        let Ok(Some(signal)) = build_signal_config(
            Some(String::from("http://localhost:9922")),
            Some(String::from("+15551234567")),
            Some(String::from("+15559876543")),
            None,
            Some(String::from("github")),
            Some(String::from("s3cret")),
        ) else {
            panic!("all three variables set should enable Signal delivery");
        };
        assert_eq!(
            signal.api_auth,
            Some((String::from("github"), String::from("s3cret")))
        );

        assert!(
            build_signal_config(
                Some(String::from("http://localhost:9922")),
                Some(String::from("+15551234567")),
                Some(String::from("+15559876543")),
                None,
                Some(String::from("github")),
                None,
            )
            .is_err(),
            "a single auth variable must stop startup"
        );
    }

    fn read_request_head(stream: &mut std::net::TcpStream) -> String {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if stream.read_exact(&mut byte).is_err() {
                break;
            }

            head.push(byte[0]);
        }

        String::from_utf8_lossy(&head).into_owned()
    }

    #[test]
    fn signal_send_fails_on_a_redirect_instead_of_following_it() {
        let Ok(listener) = std::net::TcpListener::bind("127.0.0.1:0") else {
            panic!("ephemeral port should bind");
        };
        let Ok(addr) = listener.local_addr() else {
            panic!("bound address should be readable");
        };
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let response: &[u8] = if read_request_head(&mut stream).starts_with("POST") {
                    b"HTTP/1.1 302 Found\r\nLocation: /login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                };
                let _ = stream.write_all(response);
            }
        });

        let signal = SignalConfig {
            api_url: format!("http://{addr}"),
            from_number: String::from("+15551234567"),
            operator_number: String::from("+15551234567"),
            recipients: vec![String::from("+15559876543")],
            api_auth: None,
        };
        let result = signal_send(
            &Agent::new_with_defaults(),
            &signal,
            &json!({"message": "test"}),
            SIGNAL_TIMEOUT,
            false,
        );
        assert!(
            result
                .as_ref()
                .is_err_and(|e| e.to_string().contains("302")),
            "a redirected send must not count as sent: {result:?}"
        );
    }

    #[test]
    fn signal_send_reports_why_the_bridge_refused() {
        let Ok(listener) = std::net::TcpListener::bind("127.0.0.1:0") else {
            panic!("ephemeral port should bind");
        };
        let Ok(addr) = listener.local_addr() else {
            panic!("bound address should be readable");
        };
        thread::spawn(move || {
            let Ok((mut stream, _peer)) = listener.accept() else {
                panic!("bridge connection should be accepted");
            };
            read_request_head(&mut stream);
            let reply = r#"{"error":"CAPTCHA proof required"}"#;
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .as_bytes(),
            );
        });

        let signal = SignalConfig {
            api_url: format!("http://{addr}"),
            from_number: String::from("+15551234567"),
            operator_number: String::from("+15551234567"),
            recipients: vec![String::from("+15559876543")],
            api_auth: None,
        };
        let result = signal_send(
            &Agent::new_with_defaults(),
            &signal,
            &json!({"message": "test"}),
            SIGNAL_TIMEOUT,
            false,
        );
        let Err(error) = result else {
            panic!("a refused send must not count as sent");
        };
        let error = error.to_string();
        assert!(
            error.contains("400") && error.contains("CAPTCHA proof required"),
            "the log must carry the bridge's reason: {error}"
        );
    }

    #[test]
    fn signal_send_confirmed_needs_a_bridge_reply_without_recipient_errors() {
        assert!(signal_send_confirmed(
            r#"{"timestamp":"1700000000000"}"#,
            false
        ));
        assert!(signal_send_confirmed(
            r#"[{"timestamp":"1700000000000"}]"#,
            false
        ));

        let missed = |reason: &str| {
            format!(
                r#"[{{"timestamp":"1700000000000","errors":{{"recipients":[{{"number":"+15559876543","reason":"{reason}"}}]}}}}]"#
            )
        };
        assert!(!signal_send_confirmed(
            &missed("UNREGISTERED_FAILURE"),
            false
        ));
        assert!(
            signal_send_confirmed(&missed("UNREGISTERED_FAILURE"), true),
            "a member who left Signal must not make the rest of the group receive it every hour"
        );
        assert!(signal_send_confirmed(&missed("IDENTITY_FAILURE"), true));
        assert!(
            !signal_send_confirmed(&missed("NETWORK_FAILURE"), true),
            "a member a retry can still reach keeps the group pending"
        );
        assert!(!signal_send_confirmed("[]", false));
        assert!(!signal_send_confirmed("{}", false));
        assert!(!signal_send_confirmed("", false));
        assert!(!signal_send_confirmed(
            "<html><body>Welcome</body></html>",
            false
        ));
    }

    #[test]
    fn signal_send_attaches_basic_auth_header_when_configured() {
        let Ok(listener) = std::net::TcpListener::bind("127.0.0.1:0") else {
            panic!("ephemeral port should bind");
        };
        let Ok(addr) = listener.local_addr() else {
            panic!("bound address should be readable");
        };
        let server = thread::spawn(move || {
            let Ok((mut stream, _peer)) = listener.accept() else {
                panic!("bridge connection should be accepted");
            };
            let headers = read_request_head(&mut stream);
            let reply = r#"[{"timestamp":"1700000000000"}]"#;
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .as_bytes(),
            );
            let _ = stream.flush();
            headers
        });

        let agent = Agent::new_with_defaults();
        let signal = SignalConfig {
            api_url: format!("http://{addr}"),
            from_number: String::from("+15551234567"),
            operator_number: String::from("+15551234567"),
            recipients: vec![String::from("+15559876543")],
            api_auth: Some((String::from("github"), String::from("s3cret"))),
        };
        let result = signal_send(
            &agent,
            &signal,
            &json!({"message": "test"}),
            SIGNAL_TIMEOUT,
            false,
        );
        assert!(
            result.is_ok(),
            "bridge should accept the request: {result:?}"
        );
        let headers = server
            .join()
            .unwrap_or_else(|err| panic!("server thread should finish: {err:?}"));
        let auth_value = headers.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("authorization") {
                Some(value.trim().to_owned())
            } else {
                None
            }
        });
        let expected = format!("Basic {}", STANDARD.encode("github:s3cret"));
        assert_eq!(
            auth_value.as_deref(),
            Some(expected.as_str()),
            "request should carry the basic auth header, got: {headers}"
        );
    }

    #[test]
    fn status_block_text_shows_countdown_and_warning_like_the_html_block() {
        let state = SwitchState {
            last_opened_time: Mutex::new(days_ago(4)),
            activated_at: Mutex::new(None),
            secret_token: String::from("secret"),
        };
        let block = status_block_text(&state, &test_config());

        assert!(block.contains("WARNING"));
        assert!(block.contains("2 days remaining"));
        assert!(block.contains("Days remaining: 2"));
    }

    #[test]
    fn status_block_text_shows_activated_banner_instead_of_countdown() {
        let state = SwitchState {
            last_opened_time: Mutex::new(days_ago(9)),
            activated_at: Mutex::new(Some(SystemTime::now())),
            secret_token: String::from("secret"),
        };
        let block = status_block_text(&state, &test_config());

        assert!(block.contains("ACTIVATED at "));
        assert!(!block.contains("Days remaining"));
    }

    #[test]
    fn signal_checkin_message_carries_heartbeat_link_and_status() {
        let state = SwitchState {
            last_opened_time: Mutex::new(days_ago(3)),
            activated_at: Mutex::new(None),
            secret_token: String::from("secret"),
        };
        let message = signal_checkin_message(&state, &test_config(), &[]);

        assert!(message.contains("http://localhost:6969/confirm?token=secret"));
        assert!(message.contains("Days remaining: 3"));
        assert!(!message.contains("WARNING"));
    }

    #[test]
    fn signal_checkin_message_appends_styled_briefing() {
        let state = SwitchState {
            last_opened_time: Mutex::new(days_ago(4)),
            activated_at: Mutex::new(None),
            secret_token: String::from("secret"),
        };
        let briefing = vec![
            BriefingSection::Headlines {
                heading: String::from("Hacker News"),
                items: vec![(
                    String::from("First story"),
                    String::from("https://example.com/1"),
                )],
            },
            BriefingSection::Prices {
                heading: String::from("Prices"),
                items: vec![
                    (String::from("BTC"), String::from("$46,889")),
                    (String::from("R&D"), String::from("31.42 EUR")),
                ],
            },
        ];
        let message = signal_checkin_message(&state, &test_config(), &briefing);

        assert!(message.contains("**Hacker News**\n- First story (https://example.com/1)"));
        assert!(message.contains("**Prices**\nBTC: $46,889\nR&D: 31.42 EUR"));
    }

    #[test]
    fn briefing_html_and_text_render_the_same_sections() {
        let sections = vec![
            BriefingSection::Headlines {
                heading: String::from("Finance"),
                items: vec![
                    (
                        String::from("First <story>"),
                        String::from("https://example.com/1"),
                    ),
                    (
                        String::from("Second & third"),
                        String::from("https://example.com/2?a=1&b=2"),
                    ),
                ],
            },
            BriefingSection::Prices {
                heading: String::from("Prices"),
                items: vec![
                    (String::from("BTC"), String::from("$46,889")),
                    (String::from("R&D"), String::from("31.42 EUR")),
                ],
            },
        ];

        assert_eq!(
            briefing_html(&sections),
            concat!(
                "<h2>Finance</h2><ul>",
                "<li><a href=\"https://example.com/1\">First &lt;story&gt;</a></li>",
                "<li><a href=\"https://example.com/2?a=1&amp;b=2\">Second &amp; third</a></li>",
                "</ul>",
                "<h2>Prices</h2><p>BTC: $46,889</p><p>R&amp;D: 31.42 EUR</p>"
            )
        );
        assert_eq!(
            briefing_text(&sections),
            concat!(
                "**Finance**",
                "\n- First <story> (https://example.com/1)",
                "\n- Second & third (https://example.com/2?a=1&b=2)",
                "\n\n**Prices**",
                "\nBTC: $46,889",
                "\nR&D: 31.42 EUR"
            )
        );
    }

    #[test]
    fn format_utc_renders_calendar_dates() {
        let at = |secs| UNIX_EPOCH + Duration::from_secs(secs);

        assert_eq!(format_utc(at(0)), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_utc(at(1_709_251_199)), "2024-02-29 23:59:59 UTC");
        assert_eq!(format_utc(at(1_798_705_805)), "2026-12-31 08:30:05 UTC");
        assert_eq!(format_utc(at(4_107_542_400)), "2100-03-01 00:00:00 UTC");
    }

    #[test]
    fn checkin_wait_targets_the_next_occurrence_of_the_daily_time() {
        let eight_am = Duration::from_hours(8);
        let at = |hour| Duration::from_secs(20_000 * SECS_PER_DAY) + Duration::from_hours(hour);

        assert_eq!(checkin_wait(eight_am, at(7)), Duration::from_hours(1));
        assert_eq!(checkin_wait(eight_am, at(9)), Duration::from_hours(23));
        assert_eq!(checkin_wait(eight_am, at(8)), Duration::from_hours(24));
    }
}
