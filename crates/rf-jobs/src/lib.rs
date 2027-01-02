//! File operation jobs that run on background threads, never on the caller's thread.

mod claims;
pub mod conflict;
pub mod control;
pub mod copies;
pub mod engine;
pub mod exec;
pub mod id;
pub mod journal;
pub mod naming;
pub mod pieces;
pub mod preflight;
pub mod progress;
mod remains;
pub mod report;
pub mod resolver;
pub mod spec;
pub mod testkit;
pub mod undo;

pub use claims::Scheduling;
pub use conflict::{Conflict, ConflictAction, ConflictAnswer, Decision, MTIME_TOLERANCE, decide};
pub use control::Control;
pub use copies::{
    COMPARE_ITEMS, Compared, CopyFound, check_copy, compare_with_made, compare_with_original,
};
pub use engine::{
    DefaultLanes, EngineConfig, JOURNAL_GRACE, JobEngine, JobEvent, JobSnapshot, JobState, LaneId,
    LanePolicy,
};
pub use exec::{
    Checkpoints, ExecEnv, ExecEvent, LargeFiles, MAX_DEPTH, Missing, Patience, execute,
};
pub use id::JobId;
pub use journal::{IncompleteJob, JOURNAL_FILE};
pub use naming::{MAX_NUMBERED, TEMP_SUFFIX, aside_name, numbered_name, temp_job, temp_name};
pub use pieces::{PieceCount, Pieces};
pub use preflight::{
    CaseIndex, FsKind, INFLATES_BY, INFLATES_FROM, Issue, IssueKind, Severity, check_inflation,
    check_name, check_path_len, check_size,
};
pub use progress::{PROGRESS_INTERVAL, Progress, SPEED_WINDOW, SpeedMeter};
pub use report::{
    FailureReason, ItemFailure, JobReport, Outcome, Stage, Totals, one_line, retry_spec,
};
pub use resolver::{
    ErrorAction, ErrorAnswer, NonInteractive, PasswordAsk, PreflightAnswer, Resolver,
};
pub use rf_platform::LinkKind;
pub use spec::{
    Alike, ConflictPolicy, ConvertSpec, CopyOf, CreateKind, DedupeAct, DedupeSpec,
    DeleteCopiesSpec, DeleteMethod, DeleteSpec, ErrorPolicy, FolderNames, JobKind, JobSpec,
    KnownVolume, NewName, PackSpec, Partial, Resumes, Ring, SymlinkMode, SyncSpec, TransferItem,
    TransferMode, TransferOptions, TransferSpec, Unswept, Verify,
};
pub use undo::{
    CopiedBy, CreatedItem, HistoryOrder, MovedItem, SyncedBy, TrashedItem, UNDO_LIMIT, UndoHistory,
    UndoRecord,
};
