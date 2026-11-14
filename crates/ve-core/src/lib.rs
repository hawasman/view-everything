//! The Index, Query, Category and size model shared by every part of view-everything.
//!
//! Vocabulary follows `CONTEXT.md`: an [`Index`] holds every [`Entry`](EntryId) of every
//! Indexed [`Volume`]; a [`Query`] selects which Entries count; a [`Filter`] holds the
//! Filtered Sizes that result.

mod bits;
pub mod category;
mod column;
pub mod export;
mod filter;
mod index;
pub mod owner;
pub mod owners;
pub mod paths;
pub mod query;
mod remote;
pub mod snapshot;

pub use bits::BitSet;
pub use category::{Category, CategoryMap};
pub use filter::{Filter, Totals};
pub use index::{Capacity, Children, EntryId, EntryMeta, Index, MANUAL_REFRESH, NameReader, SyncState, Volume, VolumeId};
pub use owner::{Owner, OwnerId, OwnerKind};
pub use query::{Candidate, Query, QueryContext, QueryError};
pub use remote::{AzureRemote, FtpRemote, FtpTls, Remote, S3Remote, SshRemote, WebdavRemote};
