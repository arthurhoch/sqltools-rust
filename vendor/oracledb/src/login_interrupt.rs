// SQLTools extension to the Oracle thin driver. See SQLTOOLS.md.
use std::{
    fmt, io,
    net::{Shutdown, TcpStream},
    sync::{Arc, Condvar, Mutex, Weak},
    time::Duration,
};

#[derive(Default)]
struct State {
    cancelled: bool,
    socket: Weak<TcpStream>,
}

#[derive(Default)]
struct PendingLogin {
    state: Mutex<State>,
    changed: Condvar,
}

/// Interrupts a pending login without cancelling any other session.
#[derive(Clone, Default)]
pub struct LoginInterrupt(Arc<PendingLogin>);

impl LoginInterrupt {
    pub(crate) fn track(&self, socket: &Arc<TcpStream>) -> io::Result<()> {
        let mut state = self.0.state.lock().unwrap();
        if state.cancelled {
            let _ = socket.shutdown(Shutdown::Both);
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        // A duplicate socket handle can report WSAENOTCONN on Windows while
        // the original is still reading. Interrupt the exact handle in use.
        state.socket = Arc::downgrade(socket);
        Ok(())
    }

    /// Returns whether cancellation has been requested for this login.
    pub fn is_cancelled(&self) -> bool {
        self.0.state.lock().unwrap().cancelled
    }

    pub(crate) fn check(&self) -> io::Result<()> {
        if self.is_cancelled() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        Ok(())
    }

    pub(crate) fn wait_retry(&self, delay: Duration) -> io::Result<()> {
        let state = self.0.state.lock().unwrap();
        let (state, _) = self
            .0
            .changed
            .wait_timeout_while(state, delay, |s| !s.cancelled)
            .unwrap();
        if state.cancelled {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        Ok(())
    }

    /// Wakes pending network I/O and prevents any further socket attachment.
    pub fn cancel(&self) {
        let mut state = self.0.state.lock().unwrap();
        state.cancelled = true;
        if let Some(socket) = std::mem::take(&mut state.socket).upgrade() {
            // Send the FIN before interrupting the blocking receive on Windows.
            let _ = socket.shutdown(Shutdown::Write);
            let _ = socket.shutdown(Shutdown::Read);
        }
        self.0.changed.notify_all();
    }

    /// Disarms cancellation of the socket after initialization succeeds.
    pub fn finish(&self) {
        self.0.state.lock().unwrap().socket = Weak::new();
    }
}

impl fmt::Debug for LoginInterrupt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LoginInterrupt")
            .finish_non_exhaustive()
    }
}

impl PartialEq for LoginInterrupt {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for LoginInterrupt {}
