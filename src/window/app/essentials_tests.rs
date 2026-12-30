use super::super::tests::test_input;
use super::*;

/// Tabs with these pages, and essentials that no file keeps.
fn app(urls: &[&str]) -> AuroraApp {
    let mut app = AuroraApp::new(test_input());
    for _ in 1..urls.len() {
        app.open_new_tab();
    }
    for (tab, url) in app.tabs.iter_mut().zip(urls) {
        tab.input.base_url = Some(url.to_string());
    }
    app
}

fn open_urls(app: &AuroraApp) -> Vec<String> {
    app.tabs.iter().map(|tab| tab.input.display_url()).collect()
}

fn tiles(app: &AuroraApp) -> Vec<&str> {
    let sites = app.essentials.sites.iter();
    sites.map(|site| site.url.as_str()).collect()
}

const A: &str = "https://a.com/";
const B: &str = "https://b.com/";
const C: &str = "https://c.com/";

#[test]
fn pinned_tabs_come_first_and_the_active_tab_stays_active() {
    let mut app = app(&[A, B, C]);
    app.activate_tab(1);
    app.pin_tab(2);
    assert_eq!(open_urls(&app), [C, A, B]);
    assert_eq!(app.input().display_url(), B);
    app.pin_tab(2);
    assert_eq!(open_urls(&app), [C, B, A]);
    assert_eq!((app.active, app.essential_labels().1), (1, Some(1)));

    app.unpin(0);
    assert_eq!(open_urls(&app), [B, C, A]);
    assert_eq!(tiles(&app), [B]);
    assert_eq!(app.input().display_url(), B);
}

#[test]
fn a_tile_stays_when_its_tab_is_closed_and_opens_it_again() {
    let mut app = app(&[A, B]);
    app.pin_tab(1);
    assert!(app.close_tab(0));
    assert_eq!(
        (open_urls(&app), tiles(&app)),
        (vec![A.to_string()], vec![B])
    );

    assert_eq!(app.open_essential(0).as_deref(), Some(B));
    assert_eq!((app.tabs.len(), app.active), (2, 0));
    app.activate_tab(1);
    // It has a tab now, which is shown as it is.
    assert_eq!(app.open_essential(0), None);
    assert_eq!((app.tabs.len(), app.active), (2, 0));
}

#[test]
fn only_pages_of_sites_get_one_tile_each() {
    let mut app = app(&[A, A, "aurora://local", "file:///home/me/a.html"]);
    for index in 0..4 {
        app.pin_tab(index);
    }
    assert_eq!(tiles(&app), [A]);
    let address = app.essentials.address_for("https://me:secret@b.com/x");
    assert_eq!(address.as_deref(), Some("https://b.com/x"));
    for index in 1..MAX_SITES {
        let url = format!("https://{index}.com/");
        (app.essentials).change(|sites| sites.push(Site { url, icon: None }));
    }
    assert_eq!(app.essentials.address_for(B), None);
}

#[test]
fn tiles_are_kept_in_a_file_that_windows_share() {
    let dir = std::env::temp_dir().join(format!("aurora-essentials-{}", std::process::id()));
    let file = dir.join("essentials.json");
    let icon = Some("data:image/png;base64,AAAA".to_string());
    let add = |essentials: &mut Essentials, url: &str| {
        let site = Site {
            url: url.to_string(),
            icon: icon.clone(),
        };
        essentials.change(|sites| sites.push(site));
    };
    let mut first = Essentials::kept_in(Some(file.clone()));
    let mut second = Essentials::kept_in(Some(file.clone()));
    add(&mut first, A);
    add(&mut second, B);
    assert_eq!(second.sites.len(), 2);
    let later = Essentials::kept_in(Some(file.clone()));
    assert_eq!(later.sites, second.sites);
    assert_eq!(later.sites[0].icon, icon);

    // A damaged file is as good as none.
    std::fs::write(&file, "[{").unwrap();
    assert!(Essentials::kept_in(Some(file)).sites.is_empty());
    std::fs::remove_dir_all(dir).unwrap();

    let odd = json!([1, { "url": "javascript:1" }, { "url": A, "icon": "https://a.com/i" }]);
    assert_eq!(
        sites_from(&odd),
        [Site {
            url: A.to_string(),
            icon: None
        }]
    );
}
