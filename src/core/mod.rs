mod block;
mod discovery;
mod error;
mod files;
mod page;
mod page_id;
mod parser;
mod read;
mod retrieval;
mod search;
mod session;
mod span;
mod storage;
mod structure;
mod workspace;

pub use block::{Block, BlockKind, IncomingRef, PageRefOccurrence};
pub use discovery::{WorkspaceDiscovery, discover_workspace, materialize_parent_pages};
pub use error::{CoreError, NameError, PagePathError, ParserError, SpanError};
pub use page::{FileFingerprint, Page};
pub use page_id::{
    PageId, PageLocation, PageName, ResolvedWorkspacePath, resolve_workspace_path,
    supported_workspace_markdown_path,
};
pub use parser::{editor_block_spans, parse_blocks};
pub use read::{
    BlockHandle, BlockSnapshot, FlatBlockSnapshot, IncomingPageRefSnapshot, LinkedRefEntry,
    OutgoingPageRefSnapshot, PageContentSnapshot, PageDetail, PageSummary, RefHighlightSnapshot,
    WorkspaceReadApi,
};
pub use retrieval::explore::{Exploration, ExploreMode};
pub use retrieval::{
    FollowUp, NoteEvidence, NoteLocator, NoteQuery, NoteSearch, NoteVectors, Period, SearchMode,
    SemanticQuery, TopicCounts, rank_statements,
};
pub use search::{SearchMatchField, SearchOptions, SearchResponse, SearchResult, SearchScope};
pub use session::{
    WatcherFallbackReason, WatcherMode, WorkspaceEvent, WorkspaceSearch, WorkspaceSession,
};
pub use span::SourceSpan;
pub use storage::{create_workspace_root, prepare_workspace_root, validate_workspace_folder_name};
pub use structure::{
    PageCreate, PageDeleteSubtree, PageMerge, PageMove, PageRename, StreamPageCreate,
    StreamPageDelete, apply_page_create, apply_page_delete_subtree, apply_page_merge,
    apply_page_move, apply_page_rename, apply_stream_page_create, apply_stream_page_delete,
};
pub use workspace::WorkspaceCache;
