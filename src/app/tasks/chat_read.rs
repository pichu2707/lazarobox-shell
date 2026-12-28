//! `board_read`: the app reads the board of a chat's folder through the `.lzr`
//! thread, adds the live agents it knows of, and answers the call. The panel
//! may be closed; no other repository's board or agent is read.

use super::*;
use crate::app::tool::TOOLS_OFF;
use crate::core::{
    ai::{
        chat::{approval::ApprovalAsk, engine::CallId},
        tools::registry::Family,
    },
    tasks::board_view::{self, BoardText},
};

/// The bit of a chat read's number: neither a board's own numbers nor the
/// token of a launch ever carry it.
pub(super) const CHAT_READ: u64 = 1 << 62;
const NO_FOLDER_HERE: &str = "This chat has no project folder, so it has no task board. \
     Ask the user to open a chat in the project folder.";
const NOT_HERE: &str = "No task board can be opened in this folder. Ask the user to open \
     the chat in a project folder, then press Ctrl+Space B there.";
const BROKEN: &str = "The task board of this folder cannot be read. Ask the user to open \
     it (Ctrl+Space B) to see why; .lzr/tasks.json was not changed.";

/// A `board_read` call waiting for the `.lzr` thread.
pub(crate) struct ChatRead {
    pane: PaneId,
    turn: u64,
    call: CallId,
    cloud: bool,
}

/// A board that holds no data of the project: only what to do next.
fn nothing(text: &str) -> BoardText {
    BoardText {
        text: text.to_owned(),
        tasks: 0,
        shown: 0,
    }
}

impl App {
    /// The model asks for the board: read it from the chat's folder.
    pub(crate) fn on_board_read_ask(
        &mut self,
        pane: PaneId,
        (turn, call): (u64, CallId),
        cloud: bool,
    ) -> Vec<Effect> {
        let cwd = (self.panes.get(&pane).and_then(PaneState::chat_state))
            .and_then(|chat| chat.origin_cwd())
            .map(|cwd| cwd.to_string_lossy().into_owned());
        let Some(cwd) = cwd else {
            return self.release_board(pane, turn, call, nothing(NO_FOLDER_HERE));
        };
        self.board_seq += 1;
        let seq = CHAT_READ | self.board_seq;
        let read = ChatRead {
            pane,
            turn,
            call,
            cloud,
        };
        self.board_reads.insert(seq, read);
        vec![Effect::LocalMemory(LocalCmd::TasksLoad {
            pane,
            cwd,
            root: None,
            seq,
        })]
    }

    /// The call ended before its read came back: the read is dropped.
    pub(crate) fn drop_board_read(&mut self, pane: PaneId, turn: u64, call: CallId) {
        self.board_reads
            .retain(|_, r| (r.pane, r.turn, r.call) != (pane, turn, call));
    }

    /// The `.lzr` thread answered the read `seq`.
    pub(super) fn on_board_read(
        &mut self,
        seq: u64,
        repo: Option<&Path>,
        reply: &TasksReply,
    ) -> Vec<Effect> {
        let Some(read) = self.board_reads.remove(&seq) else {
            return Vec::new();
        };
        let ChatRead {
            pane,
            turn,
            call,
            cloud,
        } = read;
        let live = (self.panes.get(&pane).and_then(PaneState::chat_state))
            .is_some_and(|chat| chat.turn() == turn && chat.phase() != Phase::Idle);
        if !live {
            return Vec::new();
        }
        // Turned off while the read was on its way, all tools or the Board
        // switch: nothing goes.
        if !self.ai.tools_enabled() || !self.offered_families(pane).contains(Family::Board) {
            return Self::deny(pane, turn, call, TOOLS_OFF);
        }
        // Never silent: a board that could not be read says why in the chat.
        let why = match reply {
            TasksReply::Failed(failure) => Some(failure_line(failure)),
            TasksReply::ReadOnly(why) => Some(why.line().to_owned()),
            TasksReply::Refused(why) => Some(format!("tasks: {why}")),
            _ => None,
        };
        if let (Some(why), Some(chat)) =
            (why, self.panes.get_mut(&pane).and_then(PaneState::chat_mut))
        {
            chat.push_system_line(why);
        }
        let (board, name) = match (reply, repo) {
            (TasksReply::Loaded(store), Some(repo)) => {
                let name = repo.file_name().unwrap_or_default().to_string_lossy();
                let agents = self.live_agents_of(repo);
                let board = board_view::render(&name, store, &agents);
                (board, board_view::line(&name))
            }
            (TasksReply::Refused(_), _) => (nothing(NOT_HERE), String::new()),
            _ => (nothing(BROKEN), String::new()),
        };
        // With no task there is nothing of the project to ask about.
        if !cloud || board.tasks == 0 {
            return self.release_board(pane, turn, call, board);
        }
        let ask = ApprovalAsk::Board {
            cloud,
            read: Some((name, board)),
        };
        self.open_prompt(pane, (turn, call), None, ask, None)
    }

    /// Gives `board` to the call.
    pub(crate) fn release_board(
        &mut self,
        pane: PaneId,
        turn: u64,
        call: CallId,
        board: BoardText,
    ) -> Vec<Effect> {
        self.dirty = true;
        vec![Effect::ToolBoard {
            pane,
            turn,
            call,
            board,
        }]
    }

    /// The live agents of the tasks of `repo`: what each is and its state,
    /// never a word an agent said.
    fn live_agents_of(&self, repo: &Path) -> Vec<(TaskId, String)> {
        let tiles = self.board_tiles();
        let agents = tiles.iter().filter_map(|tile| {
            let key = self.task_key_of(tile.key.pane())?;
            let ended = matches!(tile.chip, Chip::Done | Chip::Failed | Chip::Cancelled);
            if key.repo != repo || tile.term.is_some() && ended {
                return None;
            }
            let what = match (tile.term, tile.key) {
                (Some(program), _) => program,
                (None, AgentKey::Chat(_)) => "lazarobox chat",
                (None, AgentKey::Worker(..)) => "worker",
            };
            Some((key.id, format!("{what} {}", tile.chip.label())))
        });
        agents.collect()
    }
}
