use crate::{ImageError, ImageRef, Opts, Variant};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex};

/// Result delivered to callbacks. `Arc` because identical in-flight requests
/// share one decode; take the buffer with [`Decoded::from_shared`](crate::Decoded::from_shared)
/// (zero-copy when you are the only holder, which is the common case).
pub type LoadResult = Result<Arc<crate::Decoded>, ImageError>;

/// Identity of a request: same chain + size + variant => same key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestKey(pub u64);

#[derive(Debug, Clone)]
pub struct Request {
    pub chain: Vec<ImageRef>,
    pub width: u32,
    pub height: u32,
    pub variant: Variant,
    /// Higher runs first (e.g. visible tiles 100, near-viewport 10, rest 0).
    /// Equal priorities run FIFO.
    pub priority: i32,
}

impl Request {
    pub fn cover(chain: Vec<ImageRef>, width: u32, height: u32, priority: i32) -> Self {
        Self { chain, width, height, variant: Variant::Cover, priority }
    }

    pub fn key(&self) -> RequestKey {
        // DefaultHasher::new() uses fixed keys: deterministic within a process.
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.chain.hash(&mut h);
        self.width.hash(&mut h);
        self.height.hash(&mut h);
        self.variant.hash(&mut h);
        RequestKey(h.finish())
    }
}

#[derive(Debug, Clone)]
pub struct LoaderConfig {
    /// Worker threads = max concurrent decodes (default 3).
    pub threads: usize,
    pub opts: Opts,
}

impl LoaderConfig {
    pub fn new(opts: Opts) -> Self {
        Self { threads: 3, opts }
    }
}

type Callback = Box<dyn FnOnce(LoadResult, Option<&ImageRef>) + Send + 'static>;

struct Entry {
    req: Request,
    seq: u64,
    running: bool,
    waiters: Vec<Callback>,
}

#[derive(Default)]
struct State {
    entries: HashMap<RequestKey, Entry>,
    next_seq: u64,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
    opts: Opts,
}

/// Its worker threads are detached: dropping a `Loader` never waits for
/// them (a dialog closing on the UI thread must not wait for a download or a
/// 4K decode); each one exits once its current load returns.
pub struct Loader {
    shared: Arc<Shared>,
}

impl Loader {
    pub fn new(cfg: LoaderConfig) -> Self {
        let shared = Arc::new(Shared { state: Mutex::new(State::default()), cv: Condvar::new(), opts: cfg.opts });
        for i in 0..cfg.threads.max(1) {
            let s = shared.clone();
            // The handle is dropped: the thread is detached (see `Drop`).
            std::thread::Builder::new()
                .name(format!("heronite-img-{i}"))
                // Decoding needs little stack; keeps per-thread RSS low.
                .stack_size(512 * 1024)
                .spawn(move || worker(s))
                .expect("spawn image worker");
        }
        Self { shared }
    }

    /// Queue `req`. `done` is called on a worker thread with the result.
    pub fn submit(&self, req: Request, done: impl FnOnce(LoadResult) + Send + 'static) -> RequestKey {
        self.submit_with_source(req, move |result, _| done(result))
    }

    /// Like [`Self::submit`], also reporting the member of the chain that supplied the image.
    pub fn submit_with_source(&self, req: Request, done: impl FnOnce(LoadResult, Option<&ImageRef>) + Send + 'static) -> RequestKey {
        let key = req.key();
        let mut st = self.lock();
        if st.shutdown {
            drop(st);
            done(Err(ImageError::Panic("loader shut down".into())), None);
            return key;
        }
        let seq = st.next_seq;
        match st.entries.get_mut(&key) {
            Some(e) => {
                if !e.running && req.priority > e.req.priority {
                    e.req.priority = req.priority;
                }
                e.waiters.push(Box::new(done));
            }
            None => {
                st.next_seq += 1;
                st.entries.insert(key, Entry { req, seq, running: false, waiters: vec![Box::new(done)] });
                self.shared.cv.notify_one();
            }
        }
        key
    }

    /// Convenience: deliver the result (tagged with the key) over a std channel.
    pub fn submit_channel(&self, req: Request, tx: std::sync::mpsc::Sender<(RequestKey, LoadResult)>) -> RequestKey {
        let key = req.key();
        self.submit(req, move |r| {
            let _ = tx.send((key, r));
        })
    }

    /// Change the priority of a queued request (no effect once running).
    pub fn set_priority(&self, key: RequestKey, priority: i32) {
        if let Some(e) = self.lock().entries.get_mut(&key) {
            if !e.running {
                e.req.priority = priority;
            }
        }
    }

    /// Drop a request that has not started (e.g. its tile scrolled far away);
    /// its callbacks are discarded without being called. Running requests are
    /// left to finish. Returns true if a queued request was removed.
    pub fn cancel(&self, key: RequestKey) -> bool {
        let mut st = self.lock();
        match st.entries.get(&key) {
            Some(e) if !e.running => {
                st.entries.remove(&key);
                true
            }
            _ => false,
        }
    }

    /// Number of requests queued or running.
    pub fn pending(&self) -> usize {
        self.lock().entries.len()
    }

    pub fn opts(&self) -> &Opts {
        &self.shared.opts
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        {
            let mut st = self.lock();
            st.shutdown = true;
            // Queued (not running) requests are dropped without callbacks,
            // and so are the callbacks of running ones: none is called after
            // the loader is gone.
            st.entries.retain(|_, e| e.running);
            for e in st.entries.values_mut() {
                e.waiters.clear();
            }
        }
        // Idle workers wake up and exit; busy ones exit once their load
        // returns. Not joined: that could block the caller (the UI thread)
        // for as long as a download or a 4K decode takes.
        self.shared.cv.notify_all();
    }
}

fn worker(s: Arc<Shared>) {
    loop {
        // Pick the highest-priority queued entry (FIFO among equals).
        let (key, req) = {
            let mut st = s.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if st.shutdown {
                    return;
                }
                let best = st
                    .entries
                    .iter()
                    .filter(|(_, e)| !e.running)
                    .max_by(|a, b| a.1.req.priority.cmp(&b.1.req.priority).then(b.1.seq.cmp(&a.1.seq)))
                    .map(|(k, _)| *k);
                if let Some(k) = best {
                    let e = st.entries.get_mut(&k).unwrap();
                    e.running = true;
                    break (k, e.req.clone());
                }
                st = s.cv.wait(st).unwrap_or_else(|e| e.into_inner());
            }
        };

        let mut source = None;
        let result: LoadResult =
            match catch_unwind(AssertUnwindSafe(|| crate::load_with_source(&req.chain, req.width, req.height, req.variant, &s.opts))) {
                Ok(r) => r.map(|(image, winner)| {
                    source = Some(winner);
                    Arc::new(image)
                }),
                Err(p) => Err(ImageError::Panic(
                    p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default(),
                )),
            };

        let waiters = {
            let mut st = s.state.lock().unwrap_or_else(|e| e.into_inner());
            let waiters = st.entries.remove(&key).map(|e| e.waiters).unwrap_or_default();
            // The loader was dropped while this ran: nobody is waiting.
            if st.shutdown {
                return;
            }
            waiters
        };
        let n = waiters.len();
        let mut result = Some(result);
        for (i, cb) in waiters.into_iter().enumerate() {
            // The last waiter gets the only Arc, so `Arc::try_unwrap` succeeds
            // in the common single-waiter case (zero-copy hand-off).
            let r = if i + 1 == n { result.take().unwrap() } else { result.as_ref().unwrap().clone() };
            let _ = catch_unwind(AssertUnwindSafe(|| cb(r, source.as_deref())));
        }
    }
}
