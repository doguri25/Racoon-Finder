//! TLS for all servers that are spoken to with it: 1.2 and 1.3, and nothing older.
//!
//! Whether a certificate is the server's is for the system to say. What it does not vouch for, as the
//! certificate that a NAS has made for itself, is taken only when a person has agreed to just that one.
//! Who cannot sign with the key of the certificate is refused either way.

use std::fmt;
use std::io::{self, Read, Write};
#[cfg(any(test, feature = "ftp"))]
use std::net::Shutdown;
use std::net::{IpAddr, TcpStream};
use std::sync::{Arc, Mutex};
#[cfg(feature = "ftp")]
use std::time::{Duration, Instant};

use rf_core::RemoteProblem;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, ring};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    AlertDescription, CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct,
    SignatureScheme, StreamOwned,
};
use rustls_platform_verifier::Verifier;
use sha2::{Digest, Sha256};

use crate::pool::lock;
use crate::profile::Print;
use crate::session::{Found, Question};
use crate::stop::Stop;
use crate::wire::aside;

/// How long the end of a connection may take that has sent something.
#[cfg(feature = "ftp")]
const GOODBYE: Duration = Duration::from_secs(1);

/// How connections with TLS are made to one server. All of one `Tls` share what the server gives them to
/// be known by: some take a second connection only from who has the first.
#[derive(Clone)]
pub(crate) struct Tls {
    config: Arc<ClientConfig>,
    seen: Arc<Mutex<Seen>>,
}

/// What came of the last handshake, and what counts for the next one.
#[derive(Default)]
struct Seen {
    /// The print of who has shown that the certificate is its own.
    proven: Option<Print>,
    question: Option<Question>,
    problem: Option<RemoteProblem>,
    /// The only certificate that is taken from now on.
    only: Option<Print>,
    stop: Stop,
}

impl Tls {
    /// The system decides first. What it refuses is taken only when its print is `trusted`; the signature
    /// of the handshake is checked either way.
    pub(crate) fn new(trusted: Option<Print>) -> io::Result<Tls> {
        let provider = provider();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let judge = Judge {
            // Where the system has no certificates at all, it vouches for nobody.
            system: Verifier::new(Arc::clone(&provider)).ok().map(Arc::new),
            schemes: provider.signature_verification_algorithms,
            trusted,
            seen: Arc::clone(&seen),
        };
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| RemoteProblem::Odd)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(judge))
            .with_no_client_auth();
        Ok(Tls {
            config: Arc::new(config),
            seen,
        })
    }

    /// Does not wait for the system any more once `stop` is pulled: it may ask others on the network about
    /// a certificate.
    pub(crate) fn heeds(&self, stop: &Stop) {
        lock(&self.seen).stop = stop.clone();
    }

    /// Makes `tcp` a connection to `host` that nobody else can read. The handshake is done here; what
    /// has to be asked when it fails is in [`tell`](Self::tell).
    pub(crate) fn wrap(&self, host: &str, tcp: TcpStream) -> io::Result<TlsStream> {
        {
            let mut seen = lock(&self.seen);
            (seen.proven, seen.question, seen.problem) = (None, None, None);
        }
        let shaken = name_of(host).and_then(|name| shake_hands(&self.config, name, tcp));
        let mut seen = lock(&self.seen);
        match &shaken {
            Ok(stream) => {
                // When an earlier one is gone on with, the certificate is the one from then.
                let shown = stream.inner.conn.peer_certificates();
                seen.proven = shown.and_then(|all| all.first()).map(print_of);
            }
            Err(error) => seen.problem = RemoteProblem::of(error),
        }
        shaken
    }

    /// Tells `found` whom the last handshake was with: that the server is trusted, or what a person has to
    /// decide first.
    pub(crate) fn tell(&self, found: &dyn Found) {
        let (question, proven) = {
            let seen = lock(&self.seen);
            (seen.question, seen.proven)
        };
        match (question, proven) {
            (Some(question), _) => found.ask(question),
            (None, Some(print)) => found.trusts(print),
            (None, None) => {}
        }
    }

    /// Why the last handshake failed, where that is known.
    #[cfg(feature = "ftp")]
    pub(crate) fn problem(&self) -> Option<RemoteProblem> {
        lock(&self.seen).problem
    }

    /// From now on nobody is taken but who it was last, whomever the system vouches for: a second
    /// connection that belongs to the first.
    #[cfg(feature = "ftp")]
    pub(crate) fn only_this_one(&self) {
        let mut seen = lock(&self.seen);
        seen.only = seen.proven;
    }
}

/// It has the server's certificate in it.
impl fmt::Debug for Tls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Tls")
    }
}

/// What encrypts, signs and checks.
fn provider() -> Arc<CryptoProvider> {
    #[allow(
        deprecated,
        reason = "it only says that there is no exchange of keys against quantum computers in it; the other \
                  one needs CMake and as much room again in the program"
    )]
    Arc::new(ring::default_provider())
}

/// What a certificate for `host` is to be made out to.
fn name_of(host: &str) -> io::Result<ServerName<'static>> {
    // The network that an address of IPv6 is in (`fe80::1%en0`) is this computer's own affair.
    let address = host.split_once('%').map_or(host, |(address, _)| address);
    if let Ok(address) = address.parse::<IpAddr>() {
        return Ok(address.into());
    }
    let name = ServerName::try_from(host.to_owned());
    name.map_err(|_| RemoteProblem::NoHost.into())
}

fn shake_hands(
    config: &Arc<ClientConfig>,
    name: ServerName<'static>,
    tcp: TcpStream,
) -> io::Result<TlsStream> {
    let conn = ClientConnection::new(Arc::clone(config), name).map_err(|_| RemoteProblem::Odd)?;
    let mut inner = StreamOwned::new(conn, tcp);
    while inner.conn.is_handshaking() || inner.conn.wants_write() {
        let done = inner.conn.complete_io(&mut inner.sock);
        done.map_err(|error| why_not(&error))?;
    }
    Ok(TlsStream { inner })
}

/// What it means that a handshake ended with `error`.
fn why_not(error: &io::Error) -> io::Error {
    use rustls::Error as Of;

    let inner = error.get_ref();
    let Some(why) = inner.and_then(|inner| inner.downcast_ref::<Of>()) else {
        return error.kind().into();
    };
    let problem = match why {
        Of::InvalidCertificate(
            CertificateError::ApplicationVerificationFailure | CertificateError::BadSignature,
        ) => RemoteProblem::NotTrusted,
        // The first version of certificates, and keys of a kind that nobody takes any more.
        Of::InvalidCertificate(_)
        | Of::PeerIncompatible(_)
        | Of::AlertReceived(
            AlertDescription::ProtocolVersion
            | AlertDescription::HandshakeFailure
            | AlertDescription::InsufficientSecurity,
        ) => RemoteProblem::TooOld,
        // No TLS at all.
        Of::InvalidMessage(_) => RemoteProblem::NotThatService,
        _ => RemoteProblem::Odd,
    };
    problem.into()
}

fn print_of(certificate: &CertificateDer<'_>) -> Print {
    Print(Sha256::digest(certificate).into())
}

/// Says which certificates are taken.
struct Judge {
    system: Option<Arc<Verifier>>,
    schemes: WebPkiSupportedAlgorithms,
    trusted: Option<Print>,
    seen: Arc<Mutex<Seen>>,
}

impl fmt::Debug for Judge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Judge")
    }
}

impl Judge {
    /// Whether the system vouches for it.
    fn ask_system(
        &self,
        stop: &Stop,
        certificate: &CertificateDer<'_>,
        between: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<(), CertificateError> {
        let none = CertificateError::UnknownIssuer;
        let Some(system) = self.system.clone() else {
            return Err(none);
        };
        let certificate = certificate.clone().into_owned();
        let between: Vec<_> = between.iter().map(|it| it.clone().into_owned()).collect();
        let (name, ocsp) = (name.to_owned(), ocsp.to_vec());
        let said = aside(stop, move || {
            Ok(system.verify_server_cert(&certificate, &between, &name, &ocsp, now))
        });
        match said {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(rustls::Error::InvalidCertificate(why))) => Err(why),
            _ => Err(none),
        }
    }
}

impl ServerCertVerifier for Judge {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let refused = Err(CertificateError::ApplicationVerificationFailure.into());
        let print = print_of(end_entity);
        let (only, stop) = {
            let seen = lock(&self.seen);
            (seen.only, seen.stop.clone())
        };
        if let Some(only) = only {
            return if only == print {
                Ok(ServerCertVerified::assertion())
            } else {
                refused
            };
        }
        let said = self.ask_system(
            &stop,
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        );
        let question = match (said, self.trusted) {
            (Ok(()), _) => None,
            // Somebody else has its key: no person can agree to that.
            (Err(CertificateError::Revoked), _) => return refused,
            (Err(_), Some(trusted)) if trusted == print => None,
            (Err(_), Some(was)) => Some(Question::Changed { was, now: print }),
            (Err(_), None) => Some(Question::Unverified(print)),
        };
        if question.is_some() {
            // Nothing was found out when nobody waited for the answer.
            lock(&self.seen).question = question.filter(|_| stop.why().is_none());
            return refused;
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.schemes)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.schemes)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes.supported_schemes()
    }
}

/// A connection with TLS. An end that nobody has announced is an error and not the end of what is read.
/// Dropped, it says goodbye, unless the socket was shut before.
pub(crate) struct TlsStream {
    inner: StreamOwned<ClientConnection, TcpStream>,
}

impl TlsStream {
    pub(crate) fn socket(&self) -> &TcpStream {
        &self.inner.sock
    }

    /// Says that this was all. It can be called again when the socket takes no more just now.
    #[cfg(feature = "ftp")]
    pub(crate) fn say_goodbye(&mut self) -> io::Result<()> {
        self.inner.conn.send_close_notify();
        self.flush()
    }

    /// Reads what still comes after the goodbye until the server has ended its side too, for a moment: it
    /// may be what the next connection is known by. A server that is gone already is no error: whether all
    /// has come, it says on its other connection.
    #[cfg(feature = "ftp")]
    pub(crate) fn hear_out(&mut self) {
        let socket = &self.inner.sock;
        // The time comes first: macOS takes none for a socket that has ended on both sides. From such a one
        // nothing comes any more.
        if socket.set_read_timeout(Some(GOODBYE)).is_ok() {
            drop(socket.shutdown(Shutdown::Write));
            let (begun, mut rest) = (Instant::now(), [0; 1024]);
            while begun.elapsed() < GOODBYE && matches!(self.inner.read(&mut rest), Ok(1..)) {}
        }
        drop(self.inner.sock.shutdown(Shutdown::Both));
    }
}

impl Read for TlsStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for TlsStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.inner.write(buf)? {
            // It has as much as it keeps.
            0 if !buf.is_empty() => Err(io::ErrorKind::WouldBlock.into()),
            written => Ok(written),
        }
    }

    /// Gives all that was written to the socket.
    fn flush(&mut self) -> io::Result<()> {
        while self.inner.conn.wants_write() {
            self.inner.conn.write_tls(&mut self.inner.sock)?;
        }
        Ok(())
    }
}

impl fmt::Debug for TlsStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TlsStream")
    }
}

impl Drop for TlsStream {
    fn drop(&mut self) {
        // A goodbye that does not go at once is none.
        if self.inner.sock.set_nonblocking(true).is_ok() {
            self.inner.conn.send_close_notify();
            drop(self.flush());
            drop(self.inner.sock.set_nonblocking(false));
        }
    }
}

#[cfg(feature = "ftp")]
impl suppaftp::TlsConnector for Tls {
    type Stream = TlsStream;

    fn connect(&self, domain: &str, stream: TcpStream) -> suppaftp::FtpResult<TlsStream> {
        let wrapped = self.wrap(domain, stream);
        wrapped.map_err(suppaftp::FtpError::ConnectionError)
    }
}

#[cfg(feature = "ftp")]
impl suppaftp::TlsStream for TlsStream {
    type InnerStream = TlsStream;

    fn tcp_stream(self) -> suppaftp::FtpResult<TcpStream> {
        let socket = self.socket().try_clone();
        socket.map_err(suppaftp::FtpError::ConnectionError)
    }

    fn get_ref(&self) -> &TcpStream {
        self.socket()
    }

    fn mut_ref(&mut self) -> &mut TlsStream {
        self
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};
    use std::thread;

    use rustls::pki_types::PrivateKeyDer;
    use rustls::pki_types::pem::PemObject;
    use rustls::{ServerConfig, ServerConnection};

    use super::*;

    const NAS: &[u8] = include_bytes!("../tests/common/certs/nas.pem");
    const OTHER: &[u8] = include_bytes!("../tests/common/certs/other.pem");

    fn certificate(pem: &[u8]) -> CertificateDer<'static> {
        CertificateDer::from_pem_slice(pem).unwrap()
    }

    /// What came of who somebody is: a print, or what has to be asked.
    #[derive(Debug, Default)]
    struct Heard(Mutex<Vec<Result<Print, Question>>>);

    impl Found for Heard {
        fn met(&self, _: IpAddr) {}

        fn ask(&self, question: Question) {
            lock(&self.0).push(Err(question));
        }

        fn trusts(&self, print: Print) {
            lock(&self.0).push(Ok(print));
        }
    }

    /// Connects to a server with the certificate in `pem`, which says hello and hangs up without a goodbye.
    fn meet(
        tls: &Tls,
        pem: &'static [u8],
    ) -> (io::Result<TlsStream>, Vec<Result<Print, Question>>) {
        meet_who(tls, pem, |mut stream| {
            drop(stream.write_all(b"hello").and_then(|()| stream.flush()));
            drop(stream.sock.shutdown(Shutdown::Write));
            // The other side hangs up first, so that nothing is lost on its way.
            drop(stream.sock.read_to_end(&mut Vec::new()));
        })
    }

    /// As [`meet`], with a server that does `then`.
    fn meet_who(
        tls: &Tls,
        pem: &'static [u8],
        then: impl FnOnce(StreamOwned<ServerConnection, TcpStream>) + Send + 'static,
    ) -> (io::Result<TlsStream>, Vec<Result<Print, Question>>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate(pem)],
                PrivateKeyDer::from_pem_slice(pem).unwrap(),
            )
            .unwrap();
        thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let conn = ServerConnection::new(Arc::new(config)).unwrap();
            then(StreamOwned::new(conn, socket));
        });
        let wrapped = tls.wrap("127.0.0.1", TcpStream::connect(address).unwrap());
        let heard = Heard::default();
        tls.tell(&heard);
        (wrapped, heard.0.into_inner().unwrap())
    }

    #[test]
    fn nobody_is_taken_but_who_was_agreed_to() {
        let [nas, other] = [NAS, OTHER].map(|pem| print_of(&certificate(pem)));
        let (was, now) = (other, nas);
        for (trusted, question) in [
            (None, Question::Unverified(nas)),
            (Some(other), Question::Changed { was, now }),
        ] {
            let (wrapped, heard) = meet(&Tls::new(trusted).unwrap(), NAS);
            let problem = RemoteProblem::of(&wrapped.unwrap_err());
            assert_eq!(problem, Some(RemoteProblem::NotTrusted));
            assert_eq!(heard, [Err(question)]);
        }

        let tls = Tls::new(Some(nas)).unwrap();
        let (wrapped, heard) = meet(&tls, NAS);
        assert!(wrapped.is_ok());
        assert_eq!(heard, [Ok(nas)]);
        // What belongs to one connection is not for another one, and is nobody's to decide.
        lock(&tls.seen).only = Some(other);
        let (wrapped, heard) = meet(&tls, NAS);
        let problem = RemoteProblem::of(&wrapped.unwrap_err());
        assert_eq!(problem, Some(RemoteProblem::NotTrusted));
        assert_eq!(heard, []);
    }

    #[cfg(feature = "ftp")]
    #[test]
    fn who_is_gone_is_not_heard_out() {
        let tls = Tls::new(Some(print_of(&certificate(NAS)))).unwrap();
        let (wrapped, _) = meet_who(&tls, NAS, |mut stream| {
            drop(stream.conn.complete_io(&mut stream.sock));
            // It hangs up once something has come, without having read it. If that came together with the
            // end of the greeting, it is read already, and nothing more comes.
            let wait = Some(Duration::from_secs(1));
            stream.sock.set_read_timeout(wait).unwrap();
            drop(stream.sock.peek(&mut [0]));
        });
        let mut stream = wrapped.unwrap();
        stream.say_goodbye().unwrap();
        while matches!((&stream.inner.sock).read(&mut [0; 1024]), Ok(1..)) {}
        let begun = Instant::now();
        stream.hear_out();
        assert!(begun.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn an_end_that_nobody_has_announced_is_none() {
        let tls = Tls::new(Some(print_of(&certificate(NAS)))).unwrap();
        let (wrapped, _) = meet(&tls, NAS);
        let mut came = Vec::new();
        let error = wrapped.unwrap().read_to_end(&mut came).unwrap_err();
        assert_eq!(came, b"hello");
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }
}
