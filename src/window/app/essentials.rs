//! Essentials: sites with a tile above the tabs that is always there. A tile
//! has a tab of its own, once it is opened.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::{AuroraApp, Tab};
use crate::fetch::cookies::{profile_file, write_profile_file};
use crate::window::chrome::TabLabel;

const MAX_SITES: usize = 12;
const MAX_ICON_LENGTH: usize = 128 * 1024;

#[derive(Debug, Clone, PartialEq)]
struct Site {
    url: String,
    /// A `data:` URL.
    icon: Option<String>,
}

#[derive(Default)]
pub(in crate::window) struct Essentials {
    sites: Vec<Site>,
    /// Where they are kept between runs.
    file: Option<PathBuf>,
}

impl Essentials {
    pub(in crate::window) fn of_profile(did: &str) -> Self {
        Self::kept_in(profile_file(did, "essentials.json"))
    }

    fn kept_in(file: Option<PathBuf>) -> Self {
        let mut essentials = Self {
            sites: Vec::new(),
            file,
        };
        essentials.read();
        essentials
    }

    fn read(&mut self) {
        let Some(bytes) = self.file.as_ref().and_then(|file| std::fs::read(file).ok()) else {
            return;
        };
        match serde_json::from_slice(&bytes) {
            Ok(value) => self.sites = sites_from(&value),
            Err(error) => log::warn!("Aurora: can't read the essentials: {error}"),
        }
    }

    /// Makes a change to what the file has now: another window may have
    /// written it since.
    fn change(&mut self, change: impl FnOnce(&mut Vec<Site>)) {
        self.read();
        change(&mut self.sites);
        let Some(file) = &self.file else { return };
        let site = |site: &Site| json!({ "url": site.url, "icon": site.icon });
        let sites: Vec<Value> = self.sites.iter().map(site).collect();
        if let Err(error) = write_profile_file(file, Value::from(sites).to_string().as_bytes()) {
            log::warn!("Aurora: can't save the essentials: {error}");
        }
    }

    fn position(&self, url: &str) -> Option<usize> {
        self.sites.iter().position(|site| site.url == url)
    }

    /// The address that a tile for the page at `url` would open, if the page
    /// can have one.
    pub(super) fn address_for(&self, url: &str) -> Option<String> {
        let url = site_url(url)?;
        (self.sites.len() < MAX_SITES && self.position(&url).is_none()).then_some(url)
    }
}

fn site_url(url: &str) -> Option<String> {
    let mut url = url::Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    // Names and passwords don't belong in a file.
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    Some(url.into())
}

fn sites_from(value: &Value) -> Vec<Site> {
    let mut sites: Vec<Site> = Vec::new();
    for site in value.as_array().into_iter().flatten() {
        let Some(url) = site["url"].as_str().and_then(site_url) else {
            continue;
        };
        if sites.len() < MAX_SITES && sites.iter().all(|site| site.url != url) {
            let icon = site["icon"].as_str().and_then(small_icon);
            sites.push(Site { url, icon });
        }
    }
    sites
}

fn small_icon(icon: &str) -> Option<String> {
    (icon.starts_with("data:image/") && icon.len() <= MAX_ICON_LENGTH).then(|| icon.to_string())
}

impl AuroraApp {
    /// Gives the page in a tab a tile.
    pub(in crate::window) fn pin_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let Some(url) = self.essentials.address_for(&tab.input.display_url()) else {
            return;
        };
        let icon = tab.icon.image().and_then(small_icon);
        tab.essential = Some(url.clone());
        self.essentials.change(|sites| {
            if sites.len() < MAX_SITES && sites.iter().all(|site| site.url != url) {
                sites.push(Site { url, icon });
            }
        });
        self.arrange_tabs();
    }

    /// Takes a tile away. Its tab, if it is open, is one like the others then.
    pub(in crate::window) fn unpin(&mut self, index: usize) {
        let Some(url) = self
            .essentials
            .sites
            .get(index)
            .map(|site| site.url.clone())
        else {
            return;
        };
        self.essentials
            .change(|sites| sites.retain(|site| site.url != url));
        self.arrange_tabs();
    }

    /// Shows the tab of a tile. If it had none, there is a new one, and the
    /// address to load in it is returned.
    pub(in crate::window) fn open_essential(&mut self, index: usize) -> Option<String> {
        let url = self.essentials.sites.get(index)?.url.clone();
        if let Some(tab) = self.essential_tab(&url) {
            self.activate_tab(tab);
            return None;
        }
        self.open_new_tab();
        self.url_edit = None;
        self.tab_mut().essential = Some(url.clone());
        self.arrange_tabs();
        Some(url)
    }

    fn essential_tab(&self, url: &str) -> Option<usize> {
        let is_its_tab = |tab: &Tab| tab.essential.as_deref() == Some(url);
        self.tabs.iter().position(is_its_tab)
    }

    /// Puts the tabs that belong to tiles first, in the order of the tiles, so
    /// that going from tab to tab follows what the sidebar shows.
    fn arrange_tabs(&mut self) {
        let mut places = Vec::new();
        for tab in &mut self.tabs {
            let place = (tab.essential.as_ref()).and_then(|url| self.essentials.position(url));
            if place.is_none() {
                tab.essential = None;
            }
            places.push(place.unwrap_or(usize::MAX));
        }
        let mut order: Vec<usize> = (0..places.len()).collect();
        order.sort_by_key(|&index| places[index]);
        self.active = (order.iter())
            .position(|&index| index == self.active)
            .unwrap_or(0);
        let mut tabs: Vec<_> = self.tabs.drain(..).map(Some).collect();
        self.tabs = (order.into_iter())
            .filter_map(|index| tabs[index].take())
            .collect();
        self.pressed_page_target = None;
    }

    /// Keeps the icon that has arrived in a tab, if its tile has none yet.
    pub(super) fn keep_essential_icon(&mut self, tab: usize) {
        let tab = &self.tabs[tab];
        let (Some(url), Some(icon)) = (&tab.essential, tab.icon.image().and_then(small_icon))
        else {
            return;
        };
        let host = |url: &str| url::Url::parse(url).ok()?.host_str().map(str::to_string);
        let position = self.essentials.position(url);
        if position.is_some_and(|index| self.essentials.sites[index].icon.is_none())
            && host(url) == host(&tab.input.display_url())
        {
            self.essentials.change(|sites| {
                if let Some(site) = sites.iter_mut().find(|site| site.url == *url) {
                    site.icon = Some(icon);
                }
            });
        }
    }

    /// The tiles, and which of them is the active tab's.
    pub(super) fn essential_labels(&self) -> (Vec<TabLabel>, Option<usize>) {
        let label = |site: &Site| {
            let tab = self.essential_tab(&site.url).map(|index| &self.tabs[index]);
            let icon = tab.and_then(|tab| tab.icon.image());
            TabLabel::for_site(&site.url).with_icon(icon.or(site.icon.as_deref()))
        };
        let active = self.tab().essential.as_ref();
        (
            self.essentials.sites.iter().map(label).collect(),
            active.and_then(|url| self.essentials.position(url)),
        )
    }
}

#[cfg(test)]
#[path = "essentials_tests.rs"]
mod tests;
