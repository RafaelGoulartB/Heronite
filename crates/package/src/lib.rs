//! What every kind of extension (metadata sources, desktop themes...) shares,
//! with no interface code:
//!
//! - [`id`]: ids, author text, `https` addresses and SHA-256 digests.
//! - [`archive`]: reading a zip someone else made, safely (paths that leave
//!   it, links, bombs, names Windows cannot hold, names repeated in another
//!   case).
//! - [`net`]: the hosts an extension may reach, an address shown without
//!   its keys, and the rate of its requests.
//! - [`revocation`]: a list's `revoked` entries and the digest of an
//!   entry's permissions.
//! - [`store`]: installing a folder of files atomically, replacing,
//!   deleting, and putting back what a crash interrupted.
//! - [`lists`]: where a list of extensions is read from, where an installed
//!   one came from, a file a list names, and the copy of a list kept offline.
//!
//! Each kind of extension keeps its own manifest, file names and limits; the
//! rules above are the same for all.

pub mod archive;
pub mod id;
pub mod lists;
pub mod net;
pub mod revocation;
pub mod store;

pub use archive::{ArchiveError, ZipLimits};
pub use lists::{IndexFile, ListLocation, Origin};
pub use revocation::RevokedEntry;
