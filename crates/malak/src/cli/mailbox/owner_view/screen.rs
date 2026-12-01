use super::*;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};

fn safe(text: &str) -> Vec<Line<'static>> {
    text.lines()
        .map(|line| Line::raw(output::display(line)))
        .collect()
}

fn colour(name: &str) -> Style {
    if std::env::var_os("NO_COLOR").is_some() {
        return Style::default();
    }
    Style::default().fg(match name {
        "red" => Color::Red,
        "yellow" | "orange" => Color::Yellow,
        "blue" => Color::Blue,
        "green" => Color::Green,
        "black" => Color::Magenta,
        _ => Color::Reset,
    })
}

pub(super) fn draw(
    frame: &mut Frame,
    snapshots: &[(PathBuf, Snapshot)],
    model: &Model,
    rows: &[Row],
    items: &[Item],
    view: &View,
) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(if view.one_board { 6 } else { 4 }),
        Constraint::Min(1),
        Constraint::Length(2),
    ])
    .areas(frame.area());
    let calls = model.calls.open(None);
    let count = |delivery: &str| {
        calls
            .iter()
            .filter(|call| call["delivery"] == delivery)
            .count()
    };
    let pulse = |colour: &str| {
        model
            .pulse
            .values()
            .filter(|row| row["colour"] == colour)
            .count()
    };
    let mut heading = format!(
        "Malak · {} · Owner\nCalls: red {} · orange {} · digest {}\nPulse: red {} · yellow {} · black {} · green {}",
        if snapshots.len() == 1 {
            output::display(&snapshots[0].1.label)
        } else {
            format!("{} boards", snapshots.len())
        },
        count("tick"),
        count("listed"),
        count("digest"),
        pulse("red"),
        pulse("yellow"),
        pulse("black"),
        pulse("green")
    );
    heading.push_str(&format!(
        "\nOrders: {} in force · {} tasks",
        model
            .orders
            .iter()
            .filter(|order| order["state"] == "in force")
            .count(),
        model
            .orders
            .iter()
            .map(|order| order["tasks"].as_u64().unwrap_or(0))
            .sum::<u64>()
    ));
    if view.one_board {
        heading.push_str("\nOne-board view: other boards' calls are not shown.\nUse malak mailbox for all boards.");
    }
    frame.render_widget(Paragraph::new(heading), header);
    let [left, right] = if body.width < 100 {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Ratio(1, 3), Constraint::Ratio(2, 3)])
            .areas(body)
    } else {
        Layout::horizontal([Constraint::Percentage(35), Constraint::Percentage(65)]).areas(body)
    };
    let labels: Vec<_> = rows
        .iter()
        .map(|row| ListItem::new(row.label.clone()))
        .collect();
    let mut state =
        ListState::default().with_selected((!rows.is_empty()).then_some(view.board_row));
    let focus = Style::default().add_modifier(Modifier::BOLD);
    frame.render_stateful_widget(
        List::new(labels)
            .block(
                Block::default()
                    .title(if view.boards_focus {
                        "Boards •"
                    } else {
                        "Boards"
                    })
                    .borders(Borders::ALL),
            )
            .highlight_symbol("› ")
            .highlight_style(focus),
        left,
        &mut state,
    );
    if rows.is_empty() {
        frame.render_widget(
            Paragraph::new("No boards"),
            left.inner(ratatui::layout::Margin::new(1, 1)),
        );
    }
    let scope = rows.get(view.board_row).and_then(|row| row.path.as_ref());
    let title = if let Some(trace) = &view.trace {
        format!(
            "Trace {trace} · {} message{}",
            items.len(),
            if items.len() == 1 { "" } else { "s" }
        )
    } else {
        Tab::ALL
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                format!(
                    "{}{} {}",
                    if *tab == view.tab { "• " } else { "" },
                    index + 1,
                    tab.label()
                )
            })
            .collect::<Vec<_>>()
            .join("   ")
    };
    let outer = Block::default().title(title).borders(Borders::ALL);
    let inner = outer.inner(right);
    frame.render_widget(outer, right);
    if view.help {
        frame.render_widget(Paragraph::new("Tab: switch panes\n↑/↓: select · Enter: open a linked message\n1 Calls · 2 Pulse · 3 Briefs · 4 Rail · 5 Orders\nd: open/close the blue digest\no: open a qualified [board,channel,creation,position] link\nEsc: back · q: quit\n\nOwner reads never send, acknowledge or create messages. Agent traffic opens only through a link.").wrap(Wrap { trim: false }), inner);
    } else if let Some(input) = &view.input {
        frame.render_widget(
            Paragraph::new(format!(
                "Open link [board,channel,creation,position]\n{}\nEnter to open · Esc to cancel",
                output::display(input)
            ))
            .wrap(Wrap { trim: false }),
            inner,
        );
    } else if let Some(raw) = &view.raw {
        frame.render_widget(
            Paragraph::new(safe(raw))
                .wrap(Wrap { trim: false })
                .scroll((view.raw_scroll, 0)),
            inner,
        );
    } else {
        let (summary, listing) = if view.tab == Tab::Calls {
            let count = model.pulse.len().min(usize::from(inner.height / 3)).max(1) as u16;
            let [summary, listing] =
                Layout::vertical([Constraint::Length(count + 1), Constraint::Min(1)]).areas(inner);
            (Some(summary), listing)
        } else {
            (None, inner)
        };
        if let Some(summary) = summary {
            let lines: Vec<_> = snapshots
                .iter()
                .filter(|(path, _)| scope.is_none_or(|scope| path == scope))
                .filter_map(|(_, board)| {
                    let row = model.pulse.get(&board.id)?;
                    Some(Line::from(vec![
                        Span::styled(
                            format!(
                                "{} · {}",
                                output::display(&board.label),
                                row["colour"].as_str().unwrap_or("")
                            ),
                            colour(row["colour"].as_str().unwrap_or("")),
                        ),
                        Span::raw(format!(
                            " · {}",
                            output::display(row["reason"].as_str().unwrap_or(""))
                        )),
                    ]))
                })
                .collect();
            frame.render_widget(Paragraph::new(lines), summary);
        }
        if items.is_empty() {
            let message = if view.tab == Tab::Calls {
                if view.digest {
                    "No blue calls in the digest."
                } else {
                    "No calls need you. Press d for the blue digest."
                }
            } else {
                "No retained items."
            };
            let issues = snapshots
                .iter()
                .filter(|(path, _)| scope.is_none_or(|scope| path == scope))
                .filter_map(|(_, board)| {
                    board
                        .issue
                        .as_ref()
                        .map(|issue| format!("{}: {issue}", board.label))
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            frame.render_widget(
                Paragraph::new(safe(&format!("{message}\n\n{issues}"))).wrap(Wrap { trim: false }),
                listing,
            );
        } else {
            let items: Vec<_> = items
                .iter()
                .map(|item| ListItem::new(safe(&item.text)).style(colour(&item.colour)))
                .collect();
            let mut state = ListState::default().with_selected(Some(view.item));
            frame.render_stateful_widget(
                List::new(items)
                    .highlight_symbol("› ")
                    .highlight_style(focus),
                listing,
                &mut state,
            );
        }
    }
    let digest = if view.digest { "Digest" } else { "Calls" };
    frame.render_widget(Paragraph::new(format!("{digest} · Tab switch panes · Enter open link · o paste link · d digest\n1 Calls · 2 Pulse · 3 Briefs · 4 Rail · ? help · q quit")), footer);
}
