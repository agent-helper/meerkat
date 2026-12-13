use super::tabs;
use crate::{
    state::{State, TabPlaceLabel},
    theme::{Palette, Rgba},
};
pub(crate) fn chip(state: &State, place: &TabPlaceLabel, p: Palette) -> Option<(String, Rgba)> {
    let locale = state.locale();
    match place {
        TabPlaceLabel::Multi => Some((
            locale.text("Multiple Hosts", "多主机").to_owned(),
            p.groups[tabs::MULTI_COLOUR],
        )),
        TabPlaceLabel::Project(host, project) => Some((
            tabs::project_short(&tabs::project_name(state, host, project)),
            p.groups[tabs::project_colour(state, host, project)],
        )),
        TabPlaceLabel::Host(host) => Some((
            state.host_name(host),
            p.groups[tabs::host_colour(state, host)],
        )),
        TabPlaceLabel::None => None,
    }
}
