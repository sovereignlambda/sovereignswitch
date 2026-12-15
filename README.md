# SovereignSwitch

- [Description](#description)
- [Build](#build)
- [Usage](#usage)
- [Check-ins](#check-ins)
- [Activation](#activation)
- [Discretion](#discretion)
- [Delivery modes](#delivery-modes)
- [Configuration](#configuration)
- [Heartbeat passphrase](#heartbeat-passphrase)
- [Signal delivery](#signal-delivery)
- [Endpoints](#endpoints)
- [Deployment](#deployment)
- [Docker deployment](#docker-deployment)

## Description

SovereignSwitch is a dead man's switch: it holds a file given at startup and
delivers it to one or more recipients if the operator does not confirm a
check-in within `SS_ACTIVATION_THRESHOLD` days. The default is 7.

## Build

```bash
$ cargo build --release --locked
```

The binary is `target/release/sovereignswitch`. Every dependency is vendored in
`vendor/`, so the build downloads no crates; the Rust version is pinned in
`rust-toolchain.toml` and rustup installs it on first use. A C compiler is
needed for the TLS library.

For a static binary that runs on any Linux regardless of distribution, build
for the musl target:

```bash
$ cargo build --release --locked --target x86_64-unknown-linux-musl
```

The binary is `target/x86_64-unknown-linux-musl/release/sovereignswitch`,
statically linked with nothing to install at runtime. This target also needs
a musl C toolchain for the TLS library: the `musl-tools` package on Debian
and Ubuntu, `musl` on Arch.

## Usage

```bash
$ sovereignswitch payload.gpg
```

`payload.gpg` is any non-empty file up to 18 MB; its bytes are attached
as-is to activation messages under the same file name. It is the only
argument: senders, recipients and everything else come from the environment.
A payload file that is unreadable, empty, or oversized is a fatal error at
startup. The file is read once, at startup.

`sovereignswitch --help` lists the environment variables with a one-line
meaning and the default of each; so does running it with no file, after the
error.

## Check-ins

A check-in goes out when the program starts and every
`SS_CHECKIN_INTERVAL_DAYS` days (daily unless set) at `SS_CHECKIN_TIME`, to
the operator by email or Signal (see [Delivery modes](#delivery-modes)). It
carries three things:

- A heartbeat link. It opens a form that asks for the heartbeat passphrase;
  submitting the right one registers the heartbeat and defers the switch.
  Opening a check-in, or its link, without entering the passphrase registers
  nothing, so the link alone is not enough (see
  [Heartbeat passphrase](#heartbeat-passphrase)).
- A best-effort briefing: prices (BTC, gold and silver by default),
  ZeroHedge headlines, CNBC finance and business headlines, and Hacker News
  top stories. A source that fails to load is omitted;
  `SS_BRIEFING_SECTIONS` picks the sections and their order, and
  `SS_BRIEFING_TICKERS` the prices.
- The state of the switch: the time of the last heartbeat (`Last confirmed`),
  the whole days remaining (rounded down, so `0` means less than a day) and
  the exact activation time in UTC (`Deadline`). The check-in carries a
  warning banner within `SS_WARNING_WINDOW_DAYS` of activation, or when
  fewer days remain than `SS_CHECKIN_INTERVAL_DAYS` (with the daily default,
  less than a day); when the latter happens the banner adds that this is the
  last check-in.

The threshold is checked hourly, so the switch fires within an hour of the
deadline.

## Activation

If no heartbeat arrives within the threshold, the payload file is delivered
to every recipient exactly once, on each configured channel: email, Signal,
or both. Check-ins keep going after activation and then show an "ACTIVATED
at" banner, and the operator also receives a one-off activation notice on
each configured channel. Activation is one-way: a heartbeat after it does
not stop delivery to recipients still pending, and only a restart re-arms
the switch.

## Discretion

Nothing the program sends names it or says what it is for. A check-in reads
"Checking in. Click to confirm." above a countdown to a deadline, the
operator's notice says "Activated. Delivery to recipients is under way.",
and recipients get the file with "This file is being delivered to you as
arranged." Mail comes from the bare sender address with no display name, and
the server does not give its host name when it hands mail over (the mail
provider may still record its IP address in the headers). So tell your
recipients beforehand what to expect and from which address or number: the
message itself will not explain it.

The program never encrypts anything: the payload file is attached verbatim,
so encrypt it yourself (e.g. with GPG) before starting the program.

## Delivery modes

Each delivery channel is switched on by setting its three variables:

- **Email**: `SS_SENDER_EMAIL`, `SS_EMAIL_RECIPIENTS` and
  `SS_SENDER_EMAIL_PASSWORD`.
- **Signal**: `SS_SIGNAL_API_URL`, `SS_SIGNAL_FROM_NUMBER` and
  `SS_SIGNAL_RECIPIENTS`.

That gives three modes, and the program logs the one it picked at startup:

| Mode                       | Set                | Check-in                                      | Activation                |
| -------------------------- | ------------------ | --------------------------------------------- | ------------------------- |
| Email only                 | the email group    | Email.                                        | Email recipients.         |
| Signal only                | the Signal group   | Signal message; no email is ever sent.        | Signal recipients.        |
| Signal with email fallback | both groups        | Signal message, email as the fallback.        | Both sets of recipients.  |

The program refuses to start if neither group is set, if a group has some
but not all of its three variables, if `SS_HEARTBEAT_PASSPHRASE_HASH` is
missing, or if any variable is set to an invalid value (see
[Configuration](#configuration)).

In Signal-only mode the bridge is a single point of failure: while it is
down no check-in arrives and nothing can be delivered. A failed Signal
check-in is retried every 15 minutes until it goes through.

## Configuration

All configuration is via environment variables:

| Variable                   | Required | Default                  | Meaning                                              |
| -------------------------- | -------- | ------------------------ | ---------------------------------------------------- |
| `SS_SENDER_EMAIL`          | email    | -                        | Mailbox that sends all email.                        |
| `SS_OPERATOR_EMAIL`        | no       | -                        | Address that receives the email check-in and the activation notice. Defaults to `SS_SENDER_EMAIL`. |
| `SS_EMAIL_RECIPIENTS`      | email    | -                        | Comma-separated email addresses that receive the payload on activation. |
| `SS_SENDER_EMAIL_PASSWORD` | email    | -                        | SMTP password (or app password) for the sender.      |
| `SS_ACTIVATION_THRESHOLD`  | no       | `7`                      | Days without a heartbeat before the switch fires.    |
| `SS_CHECKIN_INTERVAL_DAYS` | no       | `1`                      | Days between check-ins: `7` for weekly, `30` for monthly. |
| `SS_CHECKIN_TIME`          | no       | `08:00`                  | Time of day (`HH:MM`, 24h, UTC) for the check-in.    |
| `SS_BIND_ADDRESS`          | no       | `127.0.0.1`              | Address the HTTP server listens on.                  |
| `SS_BIND_PORT`             | no       | `6969`                   | Port the HTTP server listens on.                     |
| `SS_PUBLIC_URL`            | no       | `http://localhost:6969`  | Base URL of the heartbeat link in check-ins.         |
| `SS_SMTP_HOST`             | no       | `smtp.gmail.com`         | SMTP server host name or IP address.                 |
| `SS_SMTP_PORT`             | no       | `465`                    | SMTP port; always implicit TLS.                      |
| `SS_WARNING_WINDOW_DAYS`   | no       | `2`                      | Days before activation at which the check-in (email or Signal) shows a pre-activation warning banner. |
| `SS_SIGNAL_API_URL`        | Signal   | -                        | Base URL of the signal-cli-rest-api bridge (e.g. `http://localhost:9922`). |
| `SS_SIGNAL_API_USER`       | no       | -                        | Username for HTTP basic auth when the bridge requires it. |
| `SS_SIGNAL_API_PASSWORD`   | no       | -                        | Password matching `SS_SIGNAL_API_USER`.              |
| `SS_SIGNAL_FROM_NUMBER`    | Signal   | -                        | Signal account phone number (E.164) that sends check-in and activation messages. |
| `SS_SIGNAL_RECIPIENTS`     | Signal   | -                        | Comma-separated Signal destinations that receive the payload on activation. |
| `SS_SIGNAL_OPERATOR_NUMBER` | no       | -                        | Signal number (E.164) that receives the check-in and the activation notice. Defaults to `SS_SIGNAL_FROM_NUMBER`. |
| `SS_SIGNAL_CHECKIN_FALLBACK_HOURS` | no       | `2`                      | Hours (`1` to `23`) after a Signal check-in at which the email check-in goes out if no heartbeat has arrived since it. Only used when both channels are enabled. |
| `SS_HEARTBEAT_PASSPHRASE_HASH` | yes      | -                        | SHA-256 hash (64 hex characters) of the passphrase that the heartbeat form asks for; see [Heartbeat passphrase](#heartbeat-passphrase). |
| `SS_BRIEFING_SECTIONS`     | no       | `prices,zerohedge,cnbcfinance,cnbcbusiness,hn` | Comma-separated briefing sections to include in the check-in, in the order given; `none` turns the briefing off. |
| `SS_BRIEFING_TICKERS`      | no       | `BTC:BTC-USD,Gold:GC=F,Silver:SI=F` | Yahoo Finance symbols for the `prices` section.      |

"email" and "Signal" in the Required column mean the variable is one of the
three that enable that channel (see [Delivery modes](#delivery-modes)).

Details on individual variables:

- `SS_ACTIVATION_THRESHOLD` must be at least `SS_CHECKIN_INTERVAL_DAYS`, and
  should be longer: when the two are equal (`1` with daily check-ins, say) a
  check-in can arrive with almost no time left, and a warning is logged at
  startup.
- `SS_CHECKIN_INTERVAL_DAYS` is counted from the start, so the next check-in
  goes out at the Nth `SS_CHECKIN_TIME` after it. It cannot be longer than
  `SS_ACTIVATION_THRESHOLD`.
- A check-in is also sent at every start, whatever the time.
- `SS_BIND_ADDRESS` defaults to loopback only, for a reverse proxy on the
  same host; `0.0.0.0` listens on every interface.
- `SS_PUBLIC_URL` must be reachable from wherever you open check-ins, and
  should be `https://`; a warning is logged at startup when it is unset, or
  when it is plain `http://` to another host. The default follows
  `SS_BIND_PORT`.
- `SS_SMTP_HOST` takes a host name or IP address, without a scheme or port.
- `SS_SMTP_PORT` expects a port using implicit TLS (e.g. `465`); ports
  expecting STARTTLS (e.g. `587`) are not supported.
- `SS_SIGNAL_API_USER` and `SS_SIGNAL_API_PASSWORD` must be set together;
  setting only one of the two is a fatal error at startup.
- `SS_SIGNAL_FROM_NUMBER` is the account's own number in E.164, e.g.
  `+15551234567`.
- `SS_SIGNAL_RECIPIENTS` takes phone numbers (E.164) and/or group IDs
  (`group.<id>`, copied whole from the bridge's group list). Anything else,
  a group ID cut short included, is a fatal error at startup.
- `SS_BRIEFING_SECTIONS` names each section at most once.
- `SS_BRIEFING_TICKERS` takes up to 20 comma-separated symbols, each
  optionally as `Label:SYMBOL` (a bare symbol is its own label): crypto
  (`ETH-USD`), stocks (`AAPL`), indices (`^GSPC`), futures (`GC=F`), FX
  (`EURUSD=X`). Each price shows to the decimals Yahoo quotes it in.
  Symbols are not looked up at startup; one that Yahoo does not know is left
  out of the check-in.

An unset or blank variable uses its default, except
`SS_HEARTBEAT_PASSPHRASE_HASH`, which has none and must be set. A variable
that is set to an invalid value is a fatal error at startup: the program
never substitutes a default for a value it cannot read, so the switch cannot
run on a threshold or check-in time other than the one written down. For the
same reason a variable whose name starts with `SS_` but is not in the table
above is fatal too: a misspelled name would otherwise leave the real
variable on its default. `SS_PUBLIC_URL` and `SS_SIGNAL_API_URL` must start
with `http://` or `https://`. The error for an invalid value names
the variable and says what it expected. The effective threshold, check-in interval,
check-in time and heartbeat URL are logged at startup.

## Heartbeat passphrase

A heartbeat needs two things: the link from a check-in and a passphrase that
only you know. Someone who reads your mailbox or your Signal messages has
the link but not the passphrase, so they cannot keep the switch from
activating.

Pick a passphrase of at least 16 characters and hash it with SHA-256, in
bash or zsh:

```bash
$ read -rs p && printf %s "$p" | sha256sum | cut -d' ' -f1; unset p
```

Type the passphrase and press Enter; nothing is shown while you type and it
stays out of the shell history. Put the 64 hex characters it prints in
`SS_HEARTBEAT_PASSPHRASE_HASH`. The server stores only this hash, never the
passphrase.

Use that command as written. `echo "passphrase" | sha256sum` hashes a
trailing newline as well, and the result will never match what you type
into the form.

Things to know:

- Spaces at either end of the passphrase are ignored, both by the command
  above and by the form.
- The form refuses a passphrase shorter than 16 characters, whatever hash is
  configured, so a shorter one can never check in.
- There is no lockout after wrong attempts, so nobody holding the link can
  block you from checking in. The 16-character minimum is what makes
  guessing impractical. The hash is a plain SHA-256, so someone who reads
  the server's environment file could test guesses quickly: choose something
  long and use it nowhere else.
- Wrong passphrases submitted through the link are counted, and your next
  heartbeat then answers `OK. Failed attempts since last time: N` instead
  of `OK`. Your own typos count. Attempts you did not make mean someone
  else holds the link, so your mailbox or Signal account has been read:
  secure it, then set a new passphrase hash and restart. The count is kept
  in memory and starts over on a restart.
- Do not let the browser save the passphrase, and do not keep it in the
  mailbox or Signal account that receives the check-ins: anyone who gets
  into those would then hold both halves.
- There is no recovery. To change a passphrase, or after forgetting one, set
  a new hash and restart, which also resets the threshold clock (see
  [Deployment](#deployment)).
- The check-in sent at every start is the test that the passphrase you
  remember matches the hash: confirm that it answers `OK`.

## Signal delivery

Signal delivery requires a running
[signal-cli-rest-api](https://github.com/bbernhard/signal-cli-rest-api)
instance linked to a Signal account. The check-in is a Signal message
to the operator number carrying the heartbeat link, the same status block
the email shows, and the same best-effort briefing rendered as styled text.
With email also enabled, if no heartbeat has arrived
`SS_SIGNAL_CHECKIN_FALLBACK_HOURS` after it, the email check-in goes out
as well; a failed Signal check-in falls back to email immediately, and the
delayed fallback does not fire for that cycle.

The operator number that receives check-ins and activation notifications is
`SS_SIGNAL_OPERATOR_NUMBER` if set, otherwise `SS_SIGNAL_FROM_NUMBER`.
When that is the sending account's own number the messages arrive in Note
to Self, which Signal normally shows without a notification, so the program
asks the bridge to notify you of them (`notify_self`). Check on your phone
that the first check-in does.

Set the bridge to trust new identity keys:
`JSON_RPC_TRUST_NEW_IDENTITIES=always` in json-rpc mode, or the account's
trust mode set to `always` through the bridge's API in normal and native
mode. By default the bridge trusts only
the first key it sees for a number, so a recipient who reinstalls Signal or
moves to a new phone can no longer be sent to until someone approves the new
key by hand, and once the switch has activated nobody will. The payload is
already encrypted, so little is lost by trusting the new key.

If the bridge requires HTTP basic auth, set `SS_SIGNAL_API_USER` and
`SS_SIGNAL_API_PASSWORD`; every bridge request then carries the
credentials. Setting only one of the two is a fatal error at startup.

The bridge holds the Signal account's keys and sees every check-in link and
the payload, and anyone who can reach its API can send messages as that
account. Run it on the same host bound to loopback
(`SS_SIGNAL_API_URL=http://localhost:9922`), or reach a remote one only over
`https://` with basic auth; never send the credentials over plain `http://`
across a network you do not control. A plain `http://` bridge URL on another
host logs a warning at startup: it is safe only where the path itself is
private, such as a container network or a VPN, and the program cannot tell
which it is. On an open network the credentials, the check-in links and the
payload can be read, and a forged reply can make a payload count as
delivered.

On activation, the payload is delivered to the destinations through the
bridge's `/v2/send` endpoint, base64-encoded with the file name preserved,
sanitized for unsafe characters. Each destination receives the payload
exactly once; if the bridge is down or a send fails, delivery is retried
hourly while email activation, when enabled, continues independently. A
one-off activation notification (no attachment) is also sent to the
operator number, retried hourly until it succeeds.

A send counts only when the bridge confirms it. A reply that reports a
recipient Signal did not accept, or one that is not the bridge's own (a
proxy's page, say), counts as a failed send and is retried. Both reply
formats are understood: the single object of bridge releases up to 0.100
and the list of 0.101 and later. A failed send is logged with the bridge's
status and the start of its reply, which names the reason.

Send each recipient a message from the sending account before you rely on
the switch, and have them answer. Signal can refuse a send until a captcha
is solved (`CAPTCHA proof required`), and the payload would otherwise be the
first message that account ever sends them, after activation, when nobody is
left to solve it. A test message brings the challenge up while you can still
answer it through the bridge's rate-limit-challenge endpoint.

A group is one destination, and a retry sends to all of it again. When the
bridge reports that the rest of a group got the payload but some members
did not, the group still counts as delivered if every one of them has left
Signal or changed keys without being trusted: no retry would reach them,
and each one would send the file to everyone else again. They are named in
the log. A member missed for any other reason keeps the group pending, so
the others can receive the payload more than once. List people by number,
not through a group, if each must get it exactly once.

Redirects from the bridge are never followed: a redirect counts as a failed
send, so `SS_SIGNAL_API_URL` must be the bridge's final URL (the `https://`
one, not an `http://` address that redirects to it).

## Endpoints

The program serves two endpoints on `SS_BIND_ADDRESS` and `SS_BIND_PORT`,
`127.0.0.1:6969` by default, so out of the box only a reverse proxy on the
same host can reach them:

- `GET /confirm?token=<token>` is the link in every check-in. It only
  shows the passphrase form and registers nothing, so a mail filter or link
  preview that follows the link cannot check in for you. The form is a bare
  password field and a `Submit` button: neither it nor the replies name the
  program or say what the page is for.
- `POST /confirm?token=<token>`, sent by that form with the passphrase,
  registers a heartbeat when both the token and the passphrase match, and
  answers `OK`, followed by a count when wrong passphrases were submitted
  through the link since your last heartbeat (see
  [Heartbeat passphrase](#heartbeat-passphrase)). A wrong passphrase
  answers `Failed` and registers nothing.
- Without the right token `/confirm` answers an empty `404`, like any other
  path, so nobody without a link can see the form or tell what runs here.
  The token is generated at startup and changes on every restart, so a link
  from before a restart shows an empty page too: use the check-in sent at
  the restart.
- `GET /health` responds `200 OK`, requires no token, and is meant for
  external uptime monitoring (e.g. Uptime Kuma). It never reads or updates
  the heartbeat clock, so a monitor pinging it can neither defer nor trigger
  activation. While a check-in is undelivered (its send failed on every
  channel tried and is being retried every 15 minutes) it responds `503`
  with the body `Failed` instead, so the monitor can tell you the switch
  cannot reach you.

The server limits what a stranger can cost it: it serves at most 64
connections at a time, closes each after one request or 10 seconds, and
reads at most 1 KB of form, and that only once the token has matched. A
client without the token therefore cannot use up the process's memory or
file descriptors, which would stop check-ins and deliveries. It can still
keep the form busy and make your own request wait, so have the reverse
proxy limit connections per client (nginx: `limit_conn`).

## Deployment

Run the binary as a long-lived service. State is in-memory only: a restart
regenerates the heartbeat token, resets the threshold clock, and invalidates
any outstanding check-ins (email or Signal), so avoid restarting except to
deploy. Every start sends a check-in at once, which carries the new link and
tells you that a restart happened; one you did not expect means the clock
was reset without you. Before activation the process also exits on its own if a scheduler
panics three ticks in a row or a scheduler thread dies, so run it under a
supervisor that restarts it, as the `Restart=always` unit below does; such
restarts carry the same costs. After activation it stays up through those
failures, so that a restart does not forget the deliveries already made.

Example systemd unit, `/etc/systemd/system/sovereignswitch.service`:

```ini
[Unit]
Description=SovereignSwitch dead man's switch
After=network-online.target
Wants=network-online.target
StartLimitIntervalSec=0

[Service]
DynamicUser=yes
LoadCredential=payload.gpg:/opt/sovereignswitch/payload.gpg
EnvironmentFile=/etc/sovereignswitch/env
ExecStart=/opt/sovereignswitch/sovereignswitch %d/payload.gpg
Restart=always
RestartSec=5

NoNewPrivileges=yes
ProtectSystem=strict
PrivateTmp=yes
RestrictSUIDSGID=yes
RemoveIPC=yes
UMask=0077
CapabilityBoundingSet=
ProtectHome=yes
PrivateDevices=yes
ProtectProc=invisible
ProtectClock=yes
ProtectHostname=yes
ProtectKernelLogs=yes
ProtectKernelModules=yes
ProtectKernelTunables=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK
RestrictNamespaces=yes
RestrictRealtime=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallErrorNumber=EPERM
LimitCORE=0

[Install]
WantedBy=multi-user.target
```

The service runs as a throwaway unprivileged user with a read-only view of
the system. The payload stays root-owned (mode `0600`) and reaches the
process through `LoadCredential`. `LimitCORE=0` keeps a crash from leaving a
core dump, which would hold the passwords and the heartbeat token.
`Restart=always` brings the service back
however it stopped, and `StartLimitIntervalSec=0` with `RestartSec=5` keeps
systemd retrying instead of giving up after a burst of failed starts.

systemd allows a unit about 1 MB of credentials in total, so with this unit
keep the payload under 1,000,000 bytes; a larger one fails every start with
`status=243/CREDENTIALS`. For a payload between that and the program's 18 MB
limit, create a system user for the service, make the payload file readable
by that user alone, and replace the `DynamicUser=yes`, `LoadCredential` and
`ExecStart` lines with:

```ini
User=sovereignswitch
ExecStart=/opt/sovereignswitch/sovereignswitch /opt/sovereignswitch/payload.gpg
```

Leave the other lines as they are: several only repeat what
`DynamicUser=yes` implies, so that this variant keeps the same sandbox.

The environment lives in `/etc/sovereignswitch/env` (mode `0600`, owned by
root):

```
SS_SENDER_EMAIL=sender@example.com
SS_EMAIL_RECIPIENTS=r1@example.com,r2@example.com
SS_SENDER_EMAIL_PASSWORD=...
SS_ACTIVATION_THRESHOLD=7
SS_CHECKIN_TIME=08:00
SS_PUBLIC_URL=https://switch.example.com
SS_HEARTBEAT_PASSPHRASE_HASH=...
```

Notes:

- The heartbeat token travels in a query string, the passphrase in the form
  submission, and the endpoint is plain HTTP, on loopback port 6969 unless
  configured otherwise. Put the service behind a reverse proxy that
  terminates TLS and set `SS_PUBLIC_URL` to the HTTPS URL in production;
  over plain HTTP anyone on the path can read both.
- Reverse proxies log the request line, and the heartbeat token is part of
  it. Turn off both the access log and the error log for the site (nginx:
  `access_log off;` and `error_log /dev/null crit;`); the error log records
  the request line whenever a request fails.
- A check-in counts only when its link is opened and the passphrase
  submitted.

## Docker deployment

The repo carries a multi-stage `Dockerfile` and a hardened
`docker-compose.yml` as an alternative to the systemd unit above.

The build stage compiles the static musl binary from the vendored
dependencies — the build needs no network. The runtime is
`gcr.io/distroless/static:nonroot`: no shell, no package manager, and a
nonroot user. The binary carries its TLS root certificates, so the image
needs no CA bundle, and the host needs nothing installed beyond Docker.

```bash
$ docker build -t sovereignswitch .
```

Version tags push the image to Docker Hub as `sovereignlambda/sovereignswitch`
(`:<version>` and `:latest`), and publish the static musl binary with its
SHA-256 checksum as a GitHub release, both only after the full CI run passes.
To deploy a published image instead of 
building on the host, replace the `build: .` line in the
compose file with `image: sovereignlambda/sovereignswitch:<version>`.

The compose file applies the same hardening the systemd unit does: a
throwaway nonroot user (uid 65534), read-only filesystem with a `tmpfs`
`/tmp`, all capabilities dropped, `no-new-privileges`, no core dumps, the
payload mounted read-only, `restart: always`, and the HTTP server published
on `127.0.0.1:6969` only, so a reverse proxy on the host reaches it exactly
as in the systemd setup. It reads the same `/etc/sovereignswitch/env` file
and adds `SS_BIND_ADDRESS=0.0.0.0` on top of it: inside the container the
server must listen on every interface for the published port to work, and
exposure is decided by the port mapping, not by the program. Never publish
the port on `0.0.0.0`.

Two differences from the systemd unit:

- The payload must be readable by uid 65534 instead of arriving through
  `LoadCredential`: `sudo chown 65534:65534 payload.gpg` and `sudo chmod
  400 payload.gpg`. There is no ~1 MB credentials cap here — the program's
  own 18 MB limit applies.
- There is no `SystemCallFilter`; Docker's default seccomp profile and the
  dropped capabilities carry that role instead.

Run `sudo docker compose up -d --build` from the directory holding the
compose file (it references absolute host paths), or `docker save` an image
built elsewhere and `docker load` it on the host. Everything in
[Deployment](#deployment) applies unchanged: state is in-memory only, every
start sends a check-in and resets the threshold clock, and `/health` is the
endpoint to monitor.
