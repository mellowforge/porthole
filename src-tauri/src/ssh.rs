use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, Handle};
use russh::keys::{
    self, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate,
    agent::client::AgentClient,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, timeout, timeout_at};

use crate::appdb::AppDb;
use crate::error::{AppError, AppResult};
use crate::model::{ConnectionProfile, DbKind, SshAttempt, SshAuth, SshConfig};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
type Channel = russh::Channel<client::Msg>;

fn error(message: impl Into<String>) -> AppError {
    AppError::SshConnection(message.into())
}

pub(crate) fn config(profile: &ConnectionProfile) -> Option<&SshConfig> {
    profile.network().ok()?.ssh.as_ref()
}

pub(crate) fn key_file_config(profile: &ConnectionProfile) -> Option<&SshConfig> {
    config(profile).filter(|ssh| matches!(ssh.auth, SshAuth::KeyFile { .. }))
}

pub(crate) fn validate(profile: &ConnectionProfile) -> AppResult<()> {
    let Some(ssh) = config(profile) else {
        return Ok(());
    };
    if !matches!(profile.kind, DbKind::Postgres | DbKind::Mysql) {
        return Err(error(
            "SSH tunnels are available for PostgreSQL, MySQL and MariaDB.",
        ));
    }
    let database = profile.network()?;
    #[cfg(windows)]
    if profile.kind == DbKind::Postgres && database.ssl_mode == crate::model::SslMode::VerifyFull {
        return Err(error(
            "PostgreSQL over SSH on Windows cannot verify the database hostname (verify-full).",
        ));
    }
    if ssh.host.trim().is_empty() || ssh.port == 0 || ssh.user.trim().is_empty() {
        return Err(error("Enter the SSH host, port and username."));
    }
    if database.host.trim().is_empty() || database.host.starts_with('/') || database.port == 0 {
        return Err(error(
            "Enter the database host and port as seen from the SSH server.",
        ));
    }
    if let SshAuth::KeyFile { private_key_path } = &ssh.auth
        && private_key_path.trim().is_empty()
    {
        return Err(error("Choose an SSH private key file."));
    }
    #[cfg(not(target_os = "macos"))]
    if matches!(ssh.auth, SshAuth::Agent { provider: Some(_) }) {
        return Err(error("Choose another SSH authentication method. The 1Password SSH agent option is available on macOS."));
    }
    Ok(())
}

fn canonical_host(host: &str) -> String {
    let host = host.trim();
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    unbracketed
        .parse::<IpAddr>()
        .map_or_else(|_| host.to_ascii_lowercase(), |ip| ip.to_string())
}

struct HostVerifier {
    endpoint: String,
    pinned: Option<String>,
    expected: Option<String>,
}

impl From<russh::Error> for AppError {
    fn from(cause: russh::Error) -> Self {
        error(cause.to_string())
    }
}

impl client::Handler for HostVerifier {
    type Error = AppError;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> AppResult<bool> {
        let key = key.public_key();
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        if self.expected.as_deref() == Some(&fingerprint) {
            return Ok(true);
        }
        let message = if self.pinned.is_some() {
            format!(
                "The SSH host key for {} changed. Verify the new fingerprint with your administrator.",
                self.endpoint
            )
        } else {
            format!(
                "Verify the SSH host key for {} before trusting this server.",
                self.endpoint
            )
        };
        Err(AppError::SshHostKey {
            message,
            algorithm: key.algorithm().to_string(),
            fingerprint,
            previous_fingerprint: self.pinned.clone(),
        })
    }
}

fn load_key(path: &Path, passphrase: Option<&str>) -> AppResult<PrivateKey> {
    match keys::load_secret_key(path, None) {
        Ok(key) => Ok(key),
        Err(keys::Error::KeyIsEncrypted) => {
            let passphrase = passphrase.ok_or_else(|| {
                AppError::SshPassphrase("Enter the passphrase for this SSH private key.".into())
            })?;
            keys::load_secret_key(path, Some(passphrase)).map_err(|_| {
                AppError::SshPassphrase(
                    "Couldn't unlock the SSH private key. Check its passphrase.".into(),
                )
            })
        }
        Err(cause) => Err(error(format!("Couldn't read the SSH private key: {cause}"))),
    }
}

#[cfg(unix)]
async fn connect_one_password_agent(home: &Path) -> AppResult<AgentClient<tokio::net::UnixStream>> {
    let socket = home.join("Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock");
    AgentClient::connect_uds(socket).await.map_err(|_| {
        error("Couldn't connect to the 1Password SSH agent. Open 1Password and enable its SSH agent.")
    })
}

async fn authenticate(
    session: &mut Handle<HostVerifier>,
    ssh: &SshConfig,
    passphrase: Option<String>,
) -> AppResult<()> {
    let user = ssh.user.trim();
    match &ssh.auth {
        SshAuth::KeyFile { private_key_path } => {
            let path = PathBuf::from(private_key_path);
            let key = tokio::task::spawn_blocking(move || load_key(&path, passphrase.as_deref()))
                .await
                .map_err(|_| error("Couldn't read the SSH private key."))??;
            let hash = rsa_hash(session, key.algorithm().is_rsa()).await?;
            let result = session
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await?;
            if !result.success() {
                return Err(error(
                    "The SSH server rejected the private key for this username.",
                ));
            }
        }
        SshAuth::Agent { provider } => {
            #[cfg(unix)]
            let mut agent = if provider.is_some() {
                let home = std::env::var_os("HOME")
                    .filter(|home| !home.is_empty())
                    .ok_or_else(|| error("Couldn't find the home directory to locate the 1Password SSH agent."))?;
                connect_one_password_agent(Path::new(&home)).await?
            } else {
                AgentClient::connect_env().await.map_err(|_| {
                    error("Couldn't connect to the SSH agent. Check that SSH_AUTH_SOCK points to a running agent.")
                })?
            };
            #[cfg(windows)]
            let mut agent = timeout(
                Duration::from_secs(2),
                AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent"),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| error("Couldn't connect to the Windows OpenSSH Authentication Agent. Start the service or choose a private key file."))?;
            if let Some(binding) = session.agent_session_binding() {
                // Older agents do not implement OpenSSH's destination-binding extension.
                let _ = agent.bind_session(binding, false).await;
            }
            let identities = agent
                .request_identities()
                .await
                .map_err(|_| error("Couldn't read the SSH agent's keys."))?;
            if identities.is_empty() {
                if provider.is_some() {
                    return Err(error("The 1Password SSH agent has no keys. Check which SSH keys are available to the agent in 1Password."));
                }
                return Err(error(
                    "The SSH agent has no keys. Load a key into the agent or choose a private key file.",
                ));
            }
            for identity in identities {
                let key = identity.public_key().into_owned();
                let Ok(hash) = rsa_hash(session, key.algorithm().is_rsa()).await else {
                    continue;
                };
                if session
                    .authenticate_publickey_with(user, key, hash, &mut agent)
                    .await
                    .is_ok_and(|result| result.success())
                {
                    return Ok(());
                }
            }
            return Err(error(
                "The SSH server rejected the agent's keys, or the agent could not sign with them.",
            ));
        }
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn connects_to_the_1password_socket_in_the_users_home() {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let socket_dir = home.path().join("Library/Group Containers/2BUA8C4S2C.com.1password/t");
        std::fs::create_dir_all(&socket_dir).unwrap();
        let listener = UnixListener::bind(socket_dir.join("agent.sock")).unwrap();

        let _client = connect_one_password_agent(home.path()).await.unwrap();
        timeout(Duration::from_secs(1), listener.accept()).await.unwrap().unwrap();
    }
}

async fn rsa_hash(session: &Handle<HostVerifier>, rsa: bool) -> AppResult<Option<HashAlg>> {
    if !rsa {
        return Ok(None);
    }
    match session.best_supported_rsa_hash().await? {
        Some(Some(hash)) => Ok(Some(hash)),
        None => Ok(Some(HashAlg::Sha256)),
        Some(None) => Err(error("The SSH server does not support RSA with SHA-2.")),
    }
}

async fn forward_channel(
    session: &Handle<HostVerifier>,
    host: &str,
    port: u16,
) -> AppResult<Channel> {
    session
        .channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0)
        .await
        .map_err(|cause| {
            error(format!(
                "The SSH server couldn't forward to {host}:{port}: {cause}"
            ))
        })
}

struct Relay {
    session: Arc<Handle<HostVerifier>>,
    _socket: SshSocket,
    host: String,
    port: u16,
    connect_timeout: Duration,
}

/// Russh runs the handshake in a separate task. Closing the shared socket
/// also stops that task when the handshake future has been cancelled.
struct SshSocket(std::net::TcpStream);

impl Drop for SshSocket {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

impl Relay {
    fn start<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
        self: &Arc<Self>,
        tasks: &mut JoinSet<()>,
        stream: T,
        first: &mut Option<Channel>,
    ) {
        let mut stream = stream;
        let first = first.take();
        let relay = self.clone();
        tasks.spawn(async move {
            let channel = match first {
                Some(channel) => channel,
                None => match timeout(
                    relay.connect_timeout,
                    forward_channel(&relay.session, &relay.host, relay.port),
                )
                .await
                {
                    Ok(Ok(channel)) => channel,
                    _ => return,
                },
            };
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut channel.into_stream()).await;
        });
    }
}

// SQLx uses a private Unix socket for transport while keeping the database host for TLS.
#[derive(Default)]
struct PostgresSocket {
    #[cfg(unix)]
    listener: Option<(tempfile::TempDir, UnixListener)>,
}

impl PostgresSocket {
    #[cfg(unix)]
    fn open(port: u16) -> AppResult<Self> {
        let dir = tempfile::Builder::new()
            .prefix("porthole-ssh-")
            .tempdir_in("/tmp")
            .map_err(|cause| error(format!("Couldn't create a private SSH socket directory: {cause}")))?;
        let listener = UnixListener::bind(dir.path().join(format!(".s.PGSQL.{port}")))
            .map_err(|cause| error(format!("Couldn't open the private SSH socket: {cause}")))?;
        Ok(Self { listener: Some((dir, listener)) })
    }

    #[cfg(unix)]
    async fn accept(&self) -> std::io::Result<tokio::net::UnixStream> {
        match &self.listener {
            Some((_, listener)) => listener.accept().await.map(|(stream, _)| stream),
            None => std::future::pending().await,
        }
    }

    #[cfg(windows)]
    async fn accept(&self) -> std::io::Result<TcpStream> {
        std::future::pending().await
    }
}

struct Worker {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// One listener per local driver transport, backed by a single authenticated SSH session.
pub(crate) struct Tunnel {
    port: u16,
    #[cfg(unix)]
    socket_dir: Option<PathBuf>,
    worker: Mutex<Option<Worker>>,
}

impl Tunnel {
    pub(crate) async fn open(
        db: &AppDb,
        profile: &ConnectionProfile,
        attempt: &SshAttempt,
        passphrase: Option<String>,
    ) -> AppResult<Self> {
        validate(profile)?;
        let target = profile.network()?;
        let ssh = target
            .ssh
            .as_ref()
            .ok_or_else(|| error("The SSH tunnel is disabled."))?;
        let host = canonical_host(&ssh.host);
        let trusted = db.ssh_fingerprint(&host, ssh.port).await?;
        let replacement = attempt
            .approved_fingerprint
            .as_ref()
            .filter(|_| attempt.replacing_fingerprint == trusted);
        let endpoint = format!("{host}:{}", ssh.port);
        let verifier = HostVerifier {
            endpoint: endpoint.clone(),
            pinned: trusted.clone(),
            expected: replacement.cloned().or_else(|| trusted.clone()),
        };
        let connect_timeout = Duration::from_secs(u64::from(profile.connect_timeout_secs.max(1)));
        let settings = Arc::new(client::Config {
            keepalive_interval: Some(Duration::from_secs(15)),
            keepalive_max: 3,
            ..Default::default()
        });
        let deadline = Instant::now() + connect_timeout;
        let timed_out = || {
            error(format!(
                "Timed out connecting to the SSH server at {endpoint}."
            ))
        };
        let dial_error = |cause| {
            error(format!(
                "Couldn't reach the SSH server at {endpoint}: {cause}"
            ))
        };
        let stream = timeout_at(deadline, TcpStream::connect((host.as_str(), ssh.port)))
            .await
            .map_err(|_| timed_out())?
            .map_err(dial_error)?;
        let socket = stream.into_std().map_err(dial_error)?;
        let guard = SshSocket(socket.try_clone().map_err(dial_error)?);
        let stream = TcpStream::from_std(socket).map_err(dial_error)?;
        let mut session = timeout_at(deadline, client::connect_stream(settings, stream, verifier))
            .await
            .map_err(|_| timed_out())?
            .map_err(|cause| match cause {
                AppError::SshConnection(message) => error(format!(
                    "Couldn't reach the SSH server at {endpoint}: {message}"
                )),
                other => other,
            })?;
        if let Some(fingerprint) = replacement
            && !db
                .trust_ssh_fingerprint(&host, ssh.port, trusted.as_deref(), fingerprint)
                .await?
        {
            return Err(error(
                "SSH trust changed in another window. Test the connection again.",
            ));
        }
        if replacement.is_none() && db.ssh_fingerprint(&host, ssh.port).await? != trusted {
            return Err(error(
                "SSH trust changed in another window. Test the connection again.",
            ));
        }
        timeout(connect_timeout, authenticate(&mut session, ssh, passphrase))
            .await
            .map_err(|_| error(format!("SSH authentication at {endpoint} timed out.")))??;

        let remote_host = canonical_host(&target.host);
        let first = timeout(
            connect_timeout,
            forward_channel(&session, &remote_host, target.port),
        )
        .await
        .map_err(|_| {
            error(format!(
                "SSH forwarding to {remote_host}:{} timed out.",
                target.port
            ))
        })??;
        let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|cause| error(format!("Couldn't open a local SSH listener: {cause}")))?;
        let port = tcp
            .local_addr()
            .map_err(|cause| error(cause.to_string()))?
            .port();
        #[cfg(unix)]
        let local_socket = if profile.kind == DbKind::Postgres {
            PostgresSocket::open(target.port)?
        } else {
            PostgresSocket::default()
        };
        #[cfg(windows)]
        let local_socket = PostgresSocket::default();
        #[cfg(unix)]
        let socket_dir = local_socket.listener.as_ref().map(|(dir, _)| dir.path().to_path_buf());
        let relay = Arc::new(Relay {
            session: Arc::new(session),
            _socket: guard,
            host: remote_host,
            port: target.port,
            connect_timeout,
        });
        let (stop, shutdown) = oneshot::channel();
        let task = tokio::spawn(relay_connections(relay, tcp, local_socket, first, shutdown));
        Ok(Self {
            port,
            #[cfg(unix)]
            socket_dir,
            worker: Mutex::new(Some(Worker { stop, task })),
        })
    }

    pub(crate) fn address(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.port))
    }

    #[cfg(unix)]
    pub(crate) fn postgres_socket_dir(&self) -> AppResult<&Path> {
        self.socket_dir
            .as_deref()
            .ok_or_else(|| error("The PostgreSQL tunnel has no local socket."))
    }

    pub(crate) async fn close(&self) {
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(|cause| cause.into_inner())
            .take();
        if let Some(Worker { stop, mut task }) = worker {
            let _ = stop.send(());
            if timeout(SHUTDOWN_TIMEOUT, &mut task).await.is_err() {
                task.abort();
                let _ = task.await;
            }
        }
    }
}

async fn relay_connections(
    relay: Arc<Relay>,
    tcp: TcpListener,
    local_socket: PostgresSocket,
    first: Channel,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut connections = JoinSet::new();
    let mut first = Some(first);
    let mut health = tokio::time::interval(Duration::from_secs(1));
    let mut forwarding = true;
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = health.tick(), if forwarding => if relay.session.is_closed() {
                forwarding = false;
                first.take();
                connections.shutdown().await;
                // Keep the local endpoints reserved until the driver closes. A pool retry
                // must never find another process listening on the former tunnel port.
            },
            result = tcp.accept() => match result {
                Ok((stream, _)) if forwarding => relay.start(&mut connections, stream, &mut first),
                Ok(_) => {},
                Err(_) => break,
            },
            result = local_socket.accept() => match result {
                Ok(stream) if forwarding => relay.start(&mut connections, stream, &mut first),
                Ok(_) => {},
                Err(_) => break,
            },
            _ = connections.join_next(), if !connections.is_empty() => {},
        }
    }
    drop(tcp);
    drop(local_socket);
    connections.shutdown().await;
    drop(first);
    let _ = timeout(
        SHUTDOWN_TIMEOUT / 2,
        relay
            .session
            .disconnect(russh::Disconnect::ByApplication, "", ""),
    )
    .await;
}
