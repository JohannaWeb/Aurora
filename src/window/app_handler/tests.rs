use crate::dom::NodePtr;
use crate::fetch::FetchedDocument;
use crate::js_engine::KeyInput;
use crate::window::app::tests::test_input;
use crate::window::app::{AuroraApp, PendingNavigation};

const PAGE: &str = "<html><body id=body style='margin:0'>
    <div id=box style='width:400px;height:400px'></div>
    <script>
        const log = [];
        for (const type of ['mouseover', 'mouseout', 'mousemove', 'mousedown', 'mouseup', 'click'])
            document.getElementById('box').addEventListener(type, e => {
                log.push(type);
                document.body.setAttribute('data-log', log.join(' '));
            });
    </script></body></html>";

/// An app whose tab shows `html`, scripts run.
fn app_with_page(html: &str) -> AuroraApp {
    let mut app = AuroraApp::new(test_input());
    let (sender, receiver) = std::sync::mpsc::channel();
    app.tab_mut().nav_generation = 1;
    app.tab_mut().pending_navigation = Some(PendingNavigation {
        generation: 1,
        url: "https://page.test/".to_string(),
        scroll_y: 0.0,
        receiver,
    });
    let page = FetchedDocument {
        url: "https://page.test/".to_string(),
        html: html.to_string(),
    };
    sender.send(Ok(page)).unwrap();
    assert!(app.poll_pending_navigation());
    app
}

fn move_to(app: &mut AuroraApp, x: f64, y: f64) {
    let insets = app.insets();
    app.mouse_x = x + f64::from(insets.left);
    app.mouse_y = y + f64::from(insets.top);
    app.update_hover_and_cursor();
}

fn find(node: &NodePtr, id: &str) -> Option<NodePtr> {
    if node.attribute("id").as_deref() == Some(id) {
        return Some(node.clone());
    }
    node.children().iter().find_map(|child| find(child, id))
}

/// The events since the last call.
fn events(app: &mut AuroraApp, seen: &mut usize) -> String {
    let body = find(&app.input().dom, "body").unwrap();
    let log = body.attribute("data-log").unwrap_or_default();
    let new = log[*seen..].trim().to_string();
    *seen = log.len();
    new
}

#[test]
fn a_press_and_the_hovered_element_outlive_the_turns_of_the_loop() {
    let mut app = app_with_page(PAGE);
    let seen = &mut 0;

    // The loop asks for a pending navigation after every event.
    move_to(&mut app, 100.0, 100.0);
    assert!(!app.follow_pending_navigation());
    assert_eq!(events(&mut app, seen), "mouseover mousemove");
    move_to(&mut app, 120.0, 110.0);
    assert!(!app.follow_pending_navigation());
    assert_eq!(events(&mut app, seen), "mousemove");

    app.press_page();
    assert!(!app.follow_pending_navigation());
    assert_eq!(events(&mut app, seen), "mousedown");
    app.handle_mouse_release();
    assert_eq!(events(&mut app, seen), "mouseup click");
}

#[test]
fn an_address_is_edited_like_a_text_field() {
    let mut app = app_with_page("<p>page</p>");
    let press = |app: &mut AuroraApp, name: &str, ctrl: bool| {
        app.handle_url_edit_key(&KeyInput {
            key: name.into(),
            text: (name.chars().count() == 1).then(|| name.into()),
            ctrl,
            ..KeyInput::default()
        })
    };
    let typed = |app: &AuroraApp| app.url_edit.as_ref().unwrap().text().to_owned();
    assert!(!press(&mut app, "a", false));

    app.edit_address();
    let edit = app.url_edit.as_ref().unwrap();
    assert_eq!(edit.selected(), "https://page.test/");
    assert!(press(&mut app, "c", true));
    assert!(press(&mut app, "a", false));
    assert_eq!(typed(&app), "a");
    crate::clipboard::write_text("b.c\n/d\n".into());
    assert!(press(&mut app, "v", true));
    for key in ["Home", "ArrowRight", "x"] {
        assert!(press(&mut app, key, false));
    }
    assert_eq!(typed(&app), "axb.c/d");
    // Shortcuts of the browser are left to it.
    assert!(!press(&mut app, "t", true));
    assert!(press(&mut app, "Escape", false));
    assert!(app.url_edit.is_none());
}
