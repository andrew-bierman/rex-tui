//! Whole-screen renders through ratatui's `TestBackend`.
use super::*;
use crate::{close::CloseDialog, close::CloseTarget, input_prompt::InputPrompt};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

/// Two split panes in the second of three tabs, one of which failed.
fn workspace() -> Value {
    let tabs = json!([
        {"id":"edit","label":"Editor"},
        {"id":"build","label":"Build"},
        {"id":"logs","label":"Logs"}
    ]);
    let pane = |id: &str, label: &str, rect: Value| {
        json!({
            "pane":id, "label":label, "rect":rect,
            "terminal":{"connected":true,"owner":true,"generation":1,"status":"Connected"},
            "frame":{"cols":20,"rows":10,"cursor":[2,0],"cells":[[{"text":"$"}]]}
        })
    };
    json!({
        "host":"h","epoch":1,"session":"s","window":"build","pane":"left",
        "connected":true,"status":"Connected",
        "sessions":[{"id":"s","label":"Work"}],
        "windows":tabs,
        "panes":[
            pane("left", "cargo", json!([0, 0, 0.5, 1])),
            pane("right", "shell", json!([0.5, 0, 0.5, 1]))
        ],
        "hosts":{"pending":false,"rows":[{
            "id":"h","label":"Laptop","active":true,"connected":true,"epoch":1,
            "sessions":[{"id":"s","label":"Work","opened":true,"selected":true,"tabs":tabs}]
        }]},
        "activity":{"rows":[
            {"host":"h","session":"s","window":"logs","epoch":1,"state":"error"}
        ]}
    })
}

fn typing() -> Screen {
    Screen {
        sidebar: false,
        ..Screen::default()
    }
}

/// Distinct colors, so a test can tell which role a cell uses.
fn themed() -> Chrome {
    Chrome {
        text: Color::Rgb(1, 1, 1),
        background: Color::Rgb(2, 2, 2),
        accent: Color::Rgb(3, 3, 3),
        border: Color::Rgb(4, 4, 4),
        muted: Color::Rgb(5, 5, 5),
        warning: Color::Rgb(6, 6, 6),
        selection_text: Some(Color::Rgb(7, 7, 7)),
        selection_background: Some(Color::Rgb(8, 8, 8)),
    }
}

fn terminal(width: u16, height: u16) -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(width, height)).unwrap()
}

fn render(screen: &mut Screen, state: &Value, problem: &str, width: u16, height: u16) -> Buffer {
    terminal(width, height)
        .draw(|frame| screen.draw(frame, state, problem, Path::new("settings.toml")))
        .unwrap()
        .buffer
        .clone()
}

fn rows(buffer: &Buffer) -> Vec<String> {
    let area = buffer.area;
    (0..area.height)
        .map(|y| {
            let mut row = String::new();
            let mut x = 0;
            while x < area.width {
                let symbol = buffer[(x, y)].symbol();
                row.push_str(symbol);
                x += (symbol.width() as u16).max(1);
            }
            row
        })
        .collect()
}

fn all(buffer: &Buffer) -> String {
    rows(buffer).join("\n")
}

/// Where `text` starts on screen.
fn find(buffer: &Buffer, text: &str) -> (u16, u16) {
    for (y, row) in rows(buffer).iter().enumerate() {
        if let Some(index) = row.find(text) {
            return (row[..index].width() as u16, y as u16);
        }
    }
    panic!("{text:?} is not in\n{}", all(buffer));
}

#[test]
fn snapshot_of_a_split_workspace_with_terminal_focus() {
    let buffer = render(&mut typing(), &workspace(), "", 80, 12);
    let expected = [
        "╭ rex-tui ─────────╮╭ Laptop › Work ───────────────────────────────────────────╮",
        "│  ▾ ● [1] Laptop  ││ ▫ Editor  ▰ Build  ▫ × Logs                              │",
        "│    ▾ [1] Work    │╰──────────────────────────────────────────────────────────╯",
        "│      ▫ Editor    │┏ ▸ cargo ━━━━━━━━━━━━━━━━━━━┓╭ · shell ───────────────────╮",
        "│      ▰ Build     │┃$                           ┃│$                           │",
        "│      ▫ × Logs    │┃                            ┃│                            │",
        "│                  │┃                            ┃│                            │",
        "│                  │┃                            ┃│                            │",
        "│                  │┃                            ┃│                            │",
        "╰──────────────────╯┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛╰────────────────────────────╯",
        " Terminal  F6 Browse  F3 Prev  F4 Next  F7 Pane                                 ",
        " F1 Help  Alt+a Attention  Alt+/ Find  F2 Session  F5 Tab  F8 Split →  F10 Exit ",
    ];
    assert_eq!(rows(&buffer), expected, "\n{}", all(&buffer));
}

#[test]
fn exactly_one_heavy_frame_marks_the_keyboard_without_color() {
    let state = workspace();
    let heavy = |screen: &mut Screen| {
        let buffer = render(screen, &state, "", 100, 24);
        let text = all(&buffer);
        assert_eq!(text.matches('┏').count(), 1, "\n{text}");
        buffer
    };

    let typing_view = heavy(&mut typing());
    let (x, y) = find(&typing_view, "▸ cargo");
    assert_eq!(typing_view[(x - 2, y)].symbol(), "┏");

    let mut browsing = Screen::default();
    let view = heavy(&mut browsing);
    assert_eq!(view[(0, 0)].symbol(), "┏");
    // Splitting and closing still act on this pane, so it stays marked.
    find(&view, "▹ cargo");
    find(&view, "· shell");

    let mut help = typing();
    help.settings_open = true;
    help.help_tab = true;
    find(&heavy(&mut help), "Keyboard shortcuts");
}

#[test]
fn a_dialog_takes_focus_and_the_cursor_from_the_pane() {
    let state = workspace();
    let mut screen = typing();
    let mut terminal = terminal(100, 24);
    let mut draw = |screen: &mut Screen| {
        let mut focused = false;
        terminal
            .draw(|frame| {
                screen.draw(frame, &state, "", Path::new("settings.toml"));
                focused = all(frame.buffer_mut()).contains("▸ cargo");
            })
            .unwrap();
        (focused, terminal.backend().cursor_visible())
    };
    assert_eq!(draw(&mut screen), (true, true));
    screen.modal = true;
    assert_eq!(draw(&mut screen), (false, false));
}

#[test]
fn focus_and_status_never_change_pane_sizes() {
    let state = workspace();
    let mut offline = state.clone();
    offline["status"] = json!("Disconnected · a long explanation of what went wrong");
    offline["connected"] = json!(false);
    for width in 38..=140 {
        let mut screen = typing();
        render(&mut screen, &state, "", width, 24);
        let sizes = screen.pane_sizes.clone();
        assert_eq!(sizes.len(), 2);
        render(&mut screen, &state, "A problem", width, 24);
        assert_eq!(screen.pane_sizes, sizes, "problem at {width}");
        render(&mut screen, &offline, "", width, 24);
        assert_eq!(screen.pane_sizes, sizes, "offline at {width}");
        screen.sidebar = true;
        render(&mut screen, &state, "", width, 24);
        assert_eq!(screen.pane_sizes, sizes, "sidebar at {width}");
        screen.start_filter();
        render(&mut screen, &state, "", width, 24);
        assert_eq!(screen.pane_sizes, sizes, "filter at {width}");
    }
}

#[test]
fn footer_shows_only_keys_that_work() {
    let state = workspace();
    let footer = |screen: &Screen, state: &Value, width| {
        let lines = screen.footer(state, "", width);
        lines
            .iter()
            .map(|line| line.to_string() + "\n")
            .collect::<String>()
    };
    let mut screen = Screen::default();
    let text = footer(&screen, &state, 140);
    assert!(text.contains("/ Filter") && text.contains("F6 Type") && text.contains("F10 Exit"));

    screen.start_filter();
    let text = footer(&screen, &state, 140);
    assert!(
        text.contains("Esc End filter") && !text.contains("F10"),
        "{text}"
    );
    screen.stop_filter();

    let empty = json!({"connected":true,"status":"Connected"});
    let text = footer(&screen, &empty, 140);
    assert!(!text.contains("F6") && !text.contains("Alt+a"), "{text}");
    screen.sidebar = false;
    let text = footer(&screen, &empty, 140);
    assert!(!text.contains("F3") && !text.contains("F7"), "{text}");

    screen.modal = true;
    assert_eq!(footer(&screen, &state, 80), " Terminal  \n Connected\n");
}

#[test]
fn footer_drops_whole_hints_and_keeps_help_and_exit() {
    let screen = typing();
    for width in 38..=140 {
        let lines = screen.footer(&workspace(), "", width);
        assert!(lines.iter().all(|line| line.width() <= width.into()));
        let last = lines.last().unwrap().to_string();
        assert!(
            last.contains("F1 Help") && last.contains("F10 Exit"),
            "{last}"
        );
    }
    let keys = &screen.footer(&workspace(), "", 80)[1].spans;
    let style = |text: &str| keys.iter().find(|span| span.content == text).unwrap().style;
    assert!(style("F1").add_modifier.contains(Modifier::BOLD));
    assert!(!style(" Help").add_modifier.contains(Modifier::BOLD));
}

#[test]
fn footer_puts_a_lost_connection_and_errors_before_the_hints() {
    let mut state = workspace();
    state["connected"] = json!(false);
    state["status"] = json!("Disconnected · timeout");
    let mut screen = typing();
    screen.settings.chrome = themed();
    for (width, height) in [(60, 15), (80, 24), (110, 30), (140, 30)] {
        let buffer = render(&mut screen, &state, "", width, height);
        let (x, y) = find(&buffer, "! Disconnected · timeout");
        assert_eq!(buffer[(x, y)].fg, themed().warning);
        assert_eq!(buffer[(x + 2, y)].fg, themed().text);
        find(&buffer, "F1 Help");
    }
    let long = "x".repeat(300);
    let last = screen.footer(&state, &long, 60).pop().unwrap().to_string();
    assert!(last.contains('…') && last.contains("F1 Help"), "{last}");
}

#[test]
fn tab_strip_shows_every_tab_that_fits_and_marks_the_rest() {
    let mut state = workspace();
    let set = |state: &mut Value, labels: &[String], active: usize| {
        state["windows"] = labels
            .iter()
            .enumerate()
            .map(|(index, label)| json!({"id":index.to_string(),"label":label}))
            .collect();
        state["window"] = json!(active.to_string());
    };
    let short: Vec<_> = (0..5).map(|index| format!("sh{index}")).collect();
    set(&mut state, &short, 4);
    let strip = rows(&render(&mut typing(), &state, "", 80, 24)).remove(1);
    assert!(short.iter().all(|name| strip.contains(name)), "{strip}");
    assert!(!strip.contains(['‹', '›']), "{strip}");

    let long: Vec<_> = (0..12)
        .map(|index| format!("{index}-a-tab-with-a-very-long-name-indeed"))
        .collect();
    set(&mut state, &long, 6);
    for width in [38, 80, 120, 200] {
        let strip = rows(&render(&mut typing(), &state, "", width, 24)).remove(1);
        for part in ["‹", "▰ 6-", "…", "›"] {
            assert!(strip.contains(part), "{part} at {width}: {strip}");
        }
    }
}

#[test]
fn long_and_wide_names_end_in_an_ellipsis_inside_the_sidebar() {
    let mut state = workspace();
    let tabs = json!([
        {"id":"build","label":"frontend-api-server"},
        {"id":"b","label":"日本語のとても長い名前"},
        {"id":"c","label":"👨‍👩‍👧👨‍👩‍👧👨‍👩‍👧👨‍👩‍👧👨‍👩‍👧👨‍👩‍👧"}
    ]);
    state["hosts"]["rows"][0]["sessions"][0]["tabs"] = tabs;
    let buffer = render(&mut Screen::default(), &state, "", 80, 24);
    let lines = rows(&buffer);
    for y in 3..6u16 {
        assert!(
            lines[usize::from(y)].contains('…'),
            "{}",
            lines[usize::from(y)]
        );
        assert_eq!(buffer[(19, y)].symbol(), "┃");
    }
    for text in ["plain text", "日本語", "👨‍👩‍👧 family", "e\u{301}clair"] {
        for cells in 0..12 {
            assert!(fit(text, cells).width() <= cells);
            assert!(tail(text, cells).width() <= cells);
        }
    }
}

#[test]
fn sidebar_keeps_the_current_tab_in_view_and_shows_a_scrollbar() {
    let mut state = workspace();
    state["hosts"]["rows"][0]["sessions"][0]["tabs"] = (0..40)
        .map(|index| json!({"id":index.to_string(),"label":format!("tab-{index}")}))
        .collect();
    state["window"] = json!("0");
    let mut screen = typing();
    let buffer = render(&mut screen, &state, "", 80, 24);
    assert_eq!(buffer[(19, 1)].symbol(), "█");
    state["window"] = json!("39");
    let buffer = render(&mut screen, &state, "", 80, 24);
    find(&buffer, "▰ tab-39");
    assert_eq!(buffer[(19, 1)].symbol(), "│");
    assert_eq!(buffer[(19, 20)].symbol(), "█");
    assert!(!all(&render(&mut typing(), &workspace(), "", 80, 24)).contains('█'));
}

#[test]
fn a_folded_current_session_stays_marked() {
    let state = workspace();
    let mut screen = Screen::default();
    find(&render(&mut screen, &state, "", 80, 24), "  ▾ [1] Work");
    screen.navigate(&state, KeyCode::Left);
    screen.navigate(&state, KeyCode::Left);
    let buffer = render(&mut screen, &state, "", 80, 24);
    let (x, y) = find(&buffer, "› ▰ ▸ [1] Work");
    // The highlight spans the row, not only its text.
    assert!((x..19).all(|x| buffer[(x, y)].modifier.contains(Modifier::REVERSED)));
}

#[test]
fn filter_field_has_the_cursor_and_is_not_a_second_selection() {
    let state = workspace();
    let mut screen = Screen::default();
    screen.start_filter();
    screen.filter_paste(&state, "log");
    let mut terminal = terminal(80, 24);
    let buffer = terminal
        .draw(|frame| screen.draw(frame, &state, "", Path::new("settings.toml")))
        .unwrap()
        .buffer
        .clone();
    let reversed = |y| (1..19).any(|x| buffer[(x, y)].modifier.contains(Modifier::REVERSED));
    let (x, y) = find(&buffer, "/ log");
    assert!(!reversed(y));
    assert_eq!((1..22).filter(|&y| reversed(y)).count(), 1);
    terminal.backend_mut().assert_cursor_position((x + 5, y));
    screen.filter_paste(&state, "zzz");
    find(&render(&mut screen, &state, "", 80, 24), "No matches");
}

#[test]
fn empty_states_say_what_is_happening_and_what_to_press() {
    let hosts = workspace()["hosts"].clone();
    let mut pending = hosts.clone();
    pending["pending"] = json!(true);
    let cases = [
        (
            json!({"status":"Add a host"}),
            "Waiting for Rex",
            "Add a host",
        ),
        (
            json!({"connected":true,"hosts":pending}),
            "Opening workspace…",
            "",
        ),
        (
            json!({"connected":true,"hosts":hosts}),
            "No sessions on this host",
            "F2 Create session",
        ),
        (
            json!({"connected":true,"hosts":hosts,"sessions":[{"id":"s"}]}),
            "Choose a session",
            "↵ Open",
        ),
        (
            json!({"connected":true,"hosts":hosts,"sessions":[{"id":"s"}],"session":"s"}),
            "No panes to show yet",
            "↵ Open",
        ),
    ];
    for (state, title, detail) in cases {
        let buffer = render(&mut Screen::default(), &state, "", 80, 25);
        let (_, y) = find(&buffer, title);
        assert!((11..=14).contains(&y), "{title} is at {y}");
        assert!(rows(&buffer)[usize::from(y)..].join("\n").contains(detail));
        // The message wraps where the pane area is narrow.
        let narrow = all(&render(&mut Screen::default(), &state, "", 40, 10));
        assert!(
            narrow.contains(title.rsplit(' ').next().unwrap()),
            "{narrow}"
        );
    }
    let state = json!({"connected":true,"sessions":[{"id":"s"}]});
    let text = all(&render(&mut typing(), &state, "", 80, 24));
    assert!(text.contains("F6 Browse") && !text.contains("↵ Open"));
}

#[test]
fn disconnected_and_tiny_panes_explain_themselves_without_resizing() {
    let mut state = workspace();
    let mut screen = typing();
    render(&mut screen, &state, "", 80, 24);
    let grids: Vec<_> = screen.pane_sizes.clone();
    state["panes"][1]["terminal"]["connected"] = json!(false);
    state["panes"][1]["terminal"]["status"] = json!("Paused");
    let buffer = render(&mut screen, &state, "", 80, 24);
    find(&buffer, "· shell ! Paused");
    assert_eq!(screen.pane_sizes, grids[..1]);

    state = workspace();
    state["panes"][0]["rect"] = json!([0, 0, 1, 0.7]);
    state["panes"][1]["rect"] = json!([0, 0.7, 1, 0.3]);
    let buffer = render(&mut screen, &state, "", 40, 12);
    find(&buffer, "· shell (too small)");
    assert_eq!(screen.pane_sizes.len(), 1);
}

#[test]
fn themes_cover_pane_chrome_but_not_pane_content() {
    let mut state = workspace();
    state["panes"][0]["frame"]["bg"] = json!(0x445566);
    state["panes"][1]["frame"] = Value::Null;
    let mut screen = typing();
    screen.settings.chrome = themed();
    let buffer = render(&mut screen, &state, "", 80, 24);
    let background = |text| buffer[find(&buffer, text)].bg;
    for text in ["┏ ▸ cargo", "▸ cargo", "· shell", "Waiting for terminal…"] {
        assert_eq!(background(text), themed().background, "{text}");
    }
    assert_eq!(background("$"), Color::Rgb(0x44, 0x55, 0x66));
    let color = |text| buffer[find(&buffer, text)].fg;
    assert_eq!(color("· shell"), themed().text);
    // The badge stands out from the name beside it.
    assert_eq!(color("× Logs"), themed().warning);
    assert_ne!(color("Logs"), themed().warning);
}

#[test]
fn settings_error_keeps_its_last_line_visible() {
    let error = "Parse /home/me/settings.toml: TOML parse error\n  |\n1 | colour = 1\n  | ^^^^^^\nunknown field `colour`";
    let mut screen = Screen {
        settings_open: true,
        ..Screen::default()
    };
    for (width, height) in [(80, 24), (60, 12)] {
        let buffer = render(&mut screen, &Value::Null, error, width, height);
        find(&buffer, "unknown field `colour`");
        find(&buffer, "E Edit  R Reload  Tab Help  Esc Close");
    }
}

#[test]
fn command_palette_keeps_its_keys_in_place_and_uses_the_theme() {
    let mut screen = Screen {
        settings_open: true,
        help_tab: true,
        command_query: Some(String::new()),
        ..Screen::default()
    };
    screen.settings.chrome = themed();
    let state = workspace();
    let buffer = render(&mut screen, &state, "", 80, 24);
    let keys = find(&buffer, "↑↓ Select  Enter Run  Esc Back");
    let selected = &buffer[find(&buffer, "› F2")];
    assert_eq!(selected.bg, themed().selection_background.unwrap());
    screen.command_query = Some("nothing matches this".into());
    let buffer = render(&mut screen, &state, "", 80, 24);
    find(&buffer, "No matching commands");
    assert_eq!(find(&buffer, "↑↓ Select  Enter Run  Esc Back"), keys);
}

#[test]
fn close_dialog_explains_before_it_asks_and_is_themed() {
    let mut state = workspace();
    let (dialog, _) = CloseDialog::start(&state, CloseTarget::Session, 1).unwrap();
    let mut question = targeted(&state, "workspace");
    question["id"] = json!(6);
    question["title"] = json!("Close Work?");
    question["description"] = json!("Ends every program. ".repeat(20));
    state["workspace"] = question;
    for (width, height) in [(38, 8), (100, 24)] {
        let mut terminal = terminal(width, height);
        let buffer = terminal
            .draw(|frame| dialog.draw(frame, &state, themed()))
            .unwrap()
            .buffer
            .clone();
        let (_, title) = find(&buffer, "Close session Work?");
        let (_, description) = find(&buffer, "Ends every");
        let (x, keys) = find(&buffer, "Enter / Esc Cancel    Y Confirm");
        assert!(title < description && description < keys);
        assert_eq!(buffer[(x, keys)].bg, themed().background);
        assert_eq!(buffer[find(&buffer, "┏")].fg, themed().warning);
    }
    let mut terminal = terminal(30, 6);
    let frame = terminal
        .draw(|frame| dialog.draw(frame, &state, themed()))
        .unwrap();
    assert!(!all(frame.buffer).contains("Confirm"));
}

#[test]
fn every_size_draws_without_overflow() {
    let state = workspace();
    let sizes = (1..=60).flat_map(|width| (1..=14).map(move |height| (width, height)));
    for (width, height) in sizes.chain([(80, 24), (400, 100)]) {
        for overlay in 0..5 {
            let mut screen = typing();
            screen.settings_open = overlay == 1 || overlay == 2;
            screen.help_tab = overlay == 2;
            screen.prompt = match overlay {
                3 => InputPrompt::find(&state).ok(),
                4 => InputPrompt::compose(&state).ok(),
                _ => None,
            };
            render(&mut screen, &state, "A problem", width, height);
        }
    }
    let text = rows(&render(&mut typing(), &state, "", 20, 5));
    assert_eq!(text[0].trim(), "Enlarge the terminal");
    assert!(text[1].contains("rex-tui"));
}

#[test]
fn no_color_keeps_reverse_and_bold() {
    let mut screen = Screen::default();
    let mut buffer = render(&mut screen, &workspace(), "", 80, 24);
    crate::style::strip_colors(&mut buffer);
    assert!(
        buffer
            .content()
            .iter()
            .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset)
    );
    let active = buffer[find(&buffer, "▰ Build  ▫ × Logs")].modifier;
    assert!(active.contains(Modifier::REVERSED | Modifier::BOLD));
}

/// The package smoke scripts search the raw output for these. Neither an escape
/// sequence nor a cell the renderer skips as unchanged may split them.
#[test]
fn smoke_test_markers_stay_contiguous_in_terminal_output() {
    // What reaches the terminal when `next` replaces `previous`.
    let written = |previous: &Buffer, next: &Buffer| {
        let mut output = Vec::new();
        let mut backend = ratatui::backend::CrosstermBackend::new(&mut output);
        ratatui::backend::Backend::draw(&mut backend, previous.diff(next).into_iter()).unwrap();
        String::from_utf8(output).unwrap()
    };
    let hosts = workspace()["hosts"].clone();
    let connected = json!({"connected":true,"status":"Connected","hosts":hosts});
    for (width, height) in [(80, 24), (100, 30), (140, 35), (160, 35), (161, 36)] {
        let draw = |screen: &mut Screen, state: &Value, problem: &str| {
            render(screen, state, problem, width, height)
        };
        let blank = Buffer::empty(Rect::new(0, 0, width, height));
        let ready = draw(&mut Screen::default(), &connected, "");
        assert!(written(&blank, &ready).contains("F2 Create session"));
        for before in [
            json!({}),
            json!({"status":"Add a host"}),
            json!({"status":"Connecting…","hosts":hosts}),
            json!({"hosts":hosts}),
        ] {
            let before = draw(&mut Screen::default(), &before, "");
            let output = written(&before, &ready);
            assert!(output.contains("F2 Create session"), "{width}x{height}");
        }

        let mut screen = Screen {
            settings_open: true,
            help_tab: true,
            ..Screen::default()
        };
        for state in [&connected, &workspace()] {
            let base = draw(&mut Screen::default(), state, "");
            screen.help_tab = true;
            let help = draw(&mut screen, state, "");
            let output = written(&base, &help);
            assert!(output.contains("Keyboard shortcuts") && output.contains("Tab Settings"));
            screen.help_tab = false;
            let settings = draw(&mut screen, state, "");
            assert!(written(&help, &settings).contains("R Reload  Tab Help"));
        }

        let base = draw(&mut Screen::default(), &workspace(), "");
        let refused = draw(
            &mut Screen::default(),
            &workspace(),
            "Focus it before pasting",
        );
        assert!(written(&base, &refused).contains("before pasting"));
    }
}
