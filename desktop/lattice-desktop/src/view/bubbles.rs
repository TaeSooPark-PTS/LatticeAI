//! The conversation: what the person wrote and what was answered.

use iced::widget::{column, container, row, text};
use iced::{Center, Element, Fill, Left, Right};
use lattice_ui_a11y::{control, region, Role};
use lattice_ui_core::chat::{Approval, Author, Decision, Turn};
use lattice_ui_core::i18n::Text;
use lattice_ui_core::routes::Route;

use super::{button_face, press_icon, say, READING};
use crate::app::{App, Message};
use crate::icons::Icon;
use crate::look;
use crate::panel::scroll;

/// Korean needs this much room between two lines to be read easily.
pub const PROSE: f32 = 1.58;

pub fn messages(app: &App) -> Element<'_, Message> {
    let turns = &app.talk.turns;
    let list: Element<'_, Message> = if turns.is_empty() {
        welcome(app)
    } else {
        let last = turns.len() - 1;
        let turns = turns.iter().enumerate();
        column(turns.map(|(at, shown)| turn(app, at, shown, at == last && app.talk.is_answering())))
            .spacing(16)
            .into()
    };
    let name = Text::Conversation.of(app.prefs.language);
    let list = region(Role::Log, name, list);
    let list = container(list).max_width(READING).width(Fill);
    let middle = container(list).padding(24).width(Fill).align_x(Center);
    scroll(Route::Brain.path(), middle)
}

fn welcome(app: &App) -> Element<'_, Message> {
    let words = say(app, Text::Welcome)
        .size(15)
        .line_height(PROSE)
        .style(look::quiet);
    let body = column![Icon::Brain.draw(32.0, |tokens| tokens.accent), words];
    container(body.spacing(16).align_x(Center))
        .padding([64, 24])
        .width(Fill)
        .align_x(Center)
        .into()
}

fn turn<'a>(app: &'a App, at: usize, turn: &'a Turn, grows: bool) -> Element<'a, Message> {
    let prose = |words: text::Text<'a>| words.size(15).line_height(PROSE);
    let mut body = column![].spacing(12);
    if !turn.text.is_empty() {
        body = body.push(prose(text(&turn.text)));
    } else if grows {
        body = body.push(prose(say(app, Text::Thinking)).style(look::quiet));
    }
    if let Some(approval) = &turn.approval {
        body = body.push(plan(app, at, approval));
    }
    if let Some(trouble) = &turn.trouble {
        body = body.push(alert(trouble));
    }
    if turn.author == Author::Person {
        let bubble = container(body).padding([12, 16]).max_width(560);
        return container(bubble.style(look::own_bubble))
            .width(Fill)
            .align_x(Right)
            .into();
    }
    let bubble = container(body).padding([14, 18]).max_width(720);
    let mut whole = column![bubble.style(look::bubble)].spacing(4);
    if !grows && !turn.text.is_empty() {
        whole = whole.push(copy(app, at));
    }
    container(whole).width(Fill).align_x(Left).into()
}

fn copy(app: &App, at: usize) -> Element<'_, Message> {
    let (words, icon) = if app.copied == Some(at) {
        (Text::Copied, Icon::Check)
    } else {
        (Text::Copy, Icon::Copy)
    };
    let face = row![
        icon.draw(14.0, |tokens| tokens.quiet),
        say(app, words).size(12)
    ];
    let face = button_face(face.spacing(6).align_y(Center), Message::Copy(at));
    let face = face.padding([6, 10]).style(look::quiet_button);
    control(words.of(app.prefs.language), Message::Copy(at), face).into()
}

fn alert(trouble: &str) -> Element<'_, Message> {
    let words = text(trouble).size(14).line_height(1.45).width(Fill);
    let strip = row![Icon::Shield.draw(16.0, |tokens| tokens.danger), words];
    container(strip.spacing(10).align_y(Center))
        .padding([10, 12])
        .style(look::alert)
        .into()
}

/// A plan of the agent, with the buttons that decide about it.
fn plan<'a>(app: &'a App, turn: usize, approval: &'a Approval) -> Element<'a, Message> {
    let title = Text::PlanTitle;
    let mut body = column![say(app, title).size(16).font(look::SEMIBOLD)].spacing(10);
    if !approval.summary.is_empty() {
        body = body.push(text(&approval.summary).size(14).line_height(1.45));
    }
    for step in &approval.steps {
        body = body.push(text(step).size(13).font(look::MONO).style(look::quiet));
    }
    let note = match approval.decision {
        Decision::Waiting => {
            let decide = |approve| Message::Decide { turn, approve };
            let buttons = row![
                press_icon(app, Icon::Close, Text::PlanDecline, decide(false), false),
                press_icon(app, Icon::Check, Text::PlanApprove, decide(true), true),
            ];
            let body = body.push(buttons.spacing(8));
            return region(Role::Group, title.of(app.prefs.language), body).into();
        }
        Decision::Sent => Text::PlanSent,
        Decision::Approved => Text::PlanApproved,
        Decision::Declined => Text::PlanDeclined,
        Decision::Expired => Text::PlanExpired,
    };
    body.push(say(app, note).size(14).style(look::quiet)).into()
}
