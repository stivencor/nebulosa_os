//! IPC endpoints (NBL-44): bounded message channels between the userspace
//! process and the kernel, with per-endpoint permission tokens.
//!
//! Pure logic, no alloc: each endpoint is a fixed-capacity ring of fixed
//! messages (4 u64 words). The kernel owns one static `IpcTable`; syscalls
//! `ipc_send`/`ipc_recv` call into it. A message send/recv with the wrong
//! token (or an unknown endpoint) is denied with a controlled error — the
//! permission criterion of the roadmap ("permisos deniegan acceso indebido").

/// Words per message (fixed size, no alloc).
pub const MSG_WORDS: usize = 4;
/// Maximum endpoints in the table.
pub const MAX_ENDPOINTS: usize = 4;
/// Messages queued per endpoint.
pub const EP_CAPACITY: usize = 8;

/// A fixed-size message (4 u64 words, 32 bytes).
pub type Msg = [u64; MSG_WORDS];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcError {
    /// Endpoint id outside the table or never created.
    NoSuchEndpoint,
    /// Token mismatch: the caller may not use this endpoint.
    BadToken,
    /// The endpoint ring is full.
    Full,
    /// The endpoint ring has no queued message.
    Empty,
}

/// One bounded FIFO of messages guarded by a permission token.
pub struct Endpoint {
    token: u64,
    ring: [Msg; EP_CAPACITY],
    head: usize,
    len: usize,
}

impl Endpoint {
    fn new(token: u64) -> Self {
        Endpoint {
            token,
            ring: [[0; MSG_WORDS]; EP_CAPACITY],
            head: 0,
            len: 0,
        }
    }

    fn send(&mut self, m: Msg) -> Result<(), IpcError> {
        if self.len == EP_CAPACITY {
            return Err(IpcError::Full);
        }
        let tail = (self.head + self.len) % EP_CAPACITY;
        self.ring[tail] = m;
        self.len += 1;
        Ok(())
    }

    fn recv(&mut self) -> Result<Msg, IpcError> {
        if self.len == 0 {
            return Err(IpcError::Empty);
        }
        let m = self.ring[self.head];
        self.head = (self.head + 1) % EP_CAPACITY;
        self.len -= 1;
        Ok(m)
    }
}

/// The kernel-side endpoint table: `endpoints[id]` exists only if created.
pub struct IpcTable {
    endpoints: [Option<Endpoint>; MAX_ENDPOINTS],
}

impl Default for IpcTable {
    fn default() -> Self {
        Self::new()
    }
}

impl IpcTable {
    pub const fn new() -> Self {
        IpcTable {
            endpoints: [const { None }; MAX_ENDPOINTS],
        }
    }

    /// Creates endpoint `id` guarded by `token`. Fails if the id is out of
    /// range or already created.
    pub fn create(&mut self, id: usize, token: u64) -> Result<(), IpcError> {
        if id >= MAX_ENDPOINTS {
            return Err(IpcError::NoSuchEndpoint);
        }
        if self.endpoints[id].is_some() {
            return Err(IpcError::Full);
        }
        self.endpoints[id] = Some(Endpoint::new(token));
        Ok(())
    }

    /// Queues a message on endpoint `id` after checking the token.
    pub fn send(&mut self, id: usize, token: u64, m: Msg) -> Result<(), IpcError> {
        match self.endpoints.get_mut(id) {
            Some(Some(ep)) if ep.token == token => ep.send(m),
            Some(Some(_)) => Err(IpcError::BadToken),
            _ => Err(IpcError::NoSuchEndpoint),
        }
    }

    /// Dequeues a message from endpoint `id` after checking the token.
    pub fn recv(&mut self, id: usize, token: u64) -> Result<Msg, IpcError> {
        match self.endpoints.get_mut(id) {
            Some(Some(ep)) if ep.token == token => ep.recv(),
            Some(Some(_)) => Err(IpcError::BadToken),
            _ => Err(IpcError::NoSuchEndpoint),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: u64 = 42;
    const M1: Msg = [1, 2, 3, 4];
    const M2: Msg = [5, 6, 7, 8];

    #[test]
    fn loopback_send_recv() {
        let mut t = IpcTable::new();
        assert_eq!(t.create(0, TOKEN), Ok(()));
        assert_eq!(t.send(0, TOKEN, M1), Ok(()));
        assert_eq!(t.recv(0, TOKEN), Ok(M1));
    }

    #[test]
    fn fifo_order() {
        let mut t = IpcTable::new();
        t.create(0, TOKEN).expect("create");
        t.send(0, TOKEN, M1).expect("send 1");
        t.send(0, TOKEN, M2).expect("send 2");
        assert_eq!(t.recv(0, TOKEN), Ok(M1));
        assert_eq!(t.recv(0, TOKEN), Ok(M2));
    }

    #[test]
    fn wrong_token_denied() {
        let mut t = IpcTable::new();
        t.create(0, TOKEN).expect("create");
        t.send(0, TOKEN, M1).expect("send");
        // Denied and non-destructive: the queued message stays queued.
        assert_eq!(t.recv(0, 999), Err(IpcError::BadToken));
        assert_eq!(t.send(0, 999, M2), Err(IpcError::BadToken));
        assert_eq!(t.recv(0, TOKEN), Ok(M1));
    }

    #[test]
    fn unknown_endpoint_denied() {
        let mut t = IpcTable::new();
        assert_eq!(t.send(0, TOKEN, M1), Err(IpcError::NoSuchEndpoint));
        assert_eq!(t.recv(0, TOKEN), Err(IpcError::NoSuchEndpoint));
        // Out-of-range ids are also NoSuchEndpoint (no panic).
        assert_eq!(
            t.send(MAX_ENDPOINTS, TOKEN, M1),
            Err(IpcError::NoSuchEndpoint)
        );
        assert_eq!(
            t.create(MAX_ENDPOINTS, TOKEN),
            Err(IpcError::NoSuchEndpoint)
        );
    }

    #[test]
    fn full_ring_rejects() {
        let mut t = IpcTable::new();
        t.create(0, TOKEN).expect("create");
        for i in 0..EP_CAPACITY {
            assert_eq!(t.send(0, TOKEN, [i as u64; MSG_WORDS]), Ok(()));
        }
        assert_eq!(t.send(0, TOKEN, M1), Err(IpcError::Full));
        // One recv frees a slot.
        assert_eq!(t.recv(0, TOKEN), Ok([0; MSG_WORDS]));
        assert_eq!(t.send(0, TOKEN, M1), Ok(()));
    }

    #[test]
    fn empty_recv_rejects() {
        let mut t = IpcTable::new();
        t.create(0, TOKEN).expect("create");
        assert_eq!(t.recv(0, TOKEN), Err(IpcError::Empty));
    }

    #[test]
    fn duplicate_create_rejected() {
        let mut t = IpcTable::new();
        assert_eq!(t.create(2, TOKEN), Ok(()));
        assert_eq!(t.create(2, TOKEN), Err(IpcError::Full));
    }
}
