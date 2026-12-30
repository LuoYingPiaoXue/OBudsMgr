//! Confirm only the sensor combination shown in the dialog. The session
//! independently checks the same combination before issuing a real start.
use super::{FindPhase, MainWindow};
use buds_session::{Command, FindStatus, FindTarget, Phase, State, find_target};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

pub fn render(ui: &MainWindow, state: &State) {
    ui.set_find_available(
        state.phase == Phase::Connected && find_target(state.placement).is_some(),
    );
    if state.phase != Phase::Connected {
        if ui.get_find_open()
            && matches!(
                ui.get_find_phase(),
                FindPhase::Starting
                    | FindPhase::Ringing
                    | FindPhase::Stopping
                    | FindPhase::Unconfirmed
                    | FindPhase::Lost
            )
        {
            ui.set_find_phase(FindPhase::Lost);
        } else {
            ui.set_find_open(false);
            ui.set_find_phase(FindPhase::Idle);
        }
        return;
    }
    // An unrelated redraw can still see Idle while the start command is in
    // the queue. Keep Esc wired to Stop instead of dismissing the dialog.
    if ui.get_find_phase() == FindPhase::Starting && state.find == FindStatus::Idle {
        return;
    }
    if matches!(
        state.find,
        FindStatus::Starting | FindStatus::Ringing | FindStatus::Unconfirmed
    ) {
        ui.set_find_open(true);
    }
    ui.set_find_phase(match state.find {
        FindStatus::Idle => FindPhase::Idle,
        FindStatus::Checking => FindPhase::Checking,
        FindStatus::Blocked => FindPhase::Blocked,
        FindStatus::Starting => FindPhase::Starting,
        FindStatus::Ringing => FindPhase::Ringing,
        FindStatus::Stopping => FindPhase::Stopping,
        FindStatus::Stopped => FindPhase::Stopped,
        FindStatus::Failed => FindPhase::Failed,
        FindStatus::Unconfirmed => FindPhase::Unconfirmed,
    });
}

pub fn confirmed(left_worn: bool, right_worn: bool) -> Command {
    Command::StartFind(match (left_worn, right_worn) {
        (false, false) => FindTarget::Out,
        (true, false) => FindTarget::LeftWorn,
        (false, true) => FindTarget::RightWorn,
        (true, true) => FindTarget::BothWorn,
    })
}

/// Keep the runtime alive for the stop acknowledgement when the window
/// or the tray exits. The link worker also attempts a stop on teardown.
pub async fn shutdown(
    commands: &mpsc::Sender<Command>,
    mut states: watch::Receiver<State>,
    pending: bool,
) {
    let needs_stop = |s: &State| s.find.active() || s.find == FindStatus::Unconfirmed;
    let _ = tokio::time::timeout(Duration::from_millis(2700), async {
        if pending || needs_stop(&states.borrow()) {
            if commands.send(Command::StopFind).await.is_err() {
                return;
            }
            // Wait until queued actions have reached the session before
            // consulting the status. Shutdown itself must not race StartFind.
            let _ = commands.reserve_many(commands.max_capacity()).await;
            let _ = states.wait_for(|s| !needs_stop(s)).await;
        }
        let _ = commands.send(Command::Shutdown).await;
    })
    .await;
}
