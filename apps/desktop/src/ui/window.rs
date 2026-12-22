//! E01 · Fenêtre sans décorations du système, à la manière d'Apple : trois pastilles
//! (fermer, réduire, agrandir) en haut à gauche, glisser la barre pour déplacer,
//! double-clic pour agrandir, bords pour redimensionner.
//!
//! Sous GNOME Wayland, la barre de secours dessinée par winit est grossière ; le carnet
//! dessine la sienne. `CARNET_DECORATIONS=systeme` rend les décorations du système.
use carnet_core::t;
use eframe::egui::{
    self, Color32, CursorIcon, Pos2, Rect, ResizeDirection, Sense, Stroke, Vec2, ViewportCommand,
};

/// Réaffiche la fenêtre au premier plan : depuis l'icône, une notification ou une relance.
pub fn show(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
}

/// Diamètre d'une pastille et pas entre deux, en points (mesures de macOS).
const DOT: f32 = 12.;
const GAP: f32 = 8.;
/// Largeur de la zone sensible des bords pour redimensionner.
const EDGE: f32 = 5.;

/// Décorations dessinées par le carnet, sauf demande contraire.
pub fn custom() -> bool {
    std::env::var("CARNET_DECORATIONS").as_deref() != Ok("systeme")
}

/// Largeur occupée par les trois pastilles.
pub const WIDTH: f32 = DOT * 3. + GAP * 2.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Light {
    Close,
    Minimize,
    Zoom,
}

fn color(light: Light, active: bool) -> (Color32, Color32) {
    if !active {
        return (
            Color32::from_rgb(0xD1, 0xD0, 0xCE),
            Color32::from_rgb(0xBF, 0xBE, 0xBC),
        );
    }
    match light {
        Light::Close => (
            Color32::from_rgb(0xFF, 0x5F, 0x57),
            Color32::from_rgb(0xE0, 0x44, 0x3E),
        ),
        Light::Minimize => (
            Color32::from_rgb(0xFE, 0xBC, 0x2E),
            Color32::from_rgb(0xDE, 0xA1, 0x23),
        ),
        Light::Zoom => (
            Color32::from_rgb(0x28, 0xC8, 0x40),
            Color32::from_rgb(0x1D, 0xAD, 0x2B),
        ),
    }
}

/// Symbole sombre montré au survol du groupe, comme macOS.
fn glyph(painter: &egui::Painter, light: Light, c: Pos2) {
    let ink = Stroke::new(1.3, Color32::from_black_alpha(150));
    let r = DOT * 0.24;
    match light {
        Light::Close => {
            painter.line_segment([c + Vec2::new(-r, -r), c + Vec2::new(r, r)], ink);
            painter.line_segment([c + Vec2::new(-r, r), c + Vec2::new(r, -r)], ink);
        }
        Light::Minimize => {
            painter.line_segment(
                [c + Vec2::new(-r * 1.2, 0.), c + Vec2::new(r * 1.2, 0.)],
                ink,
            );
        }
        Light::Zoom => {
            // Deux triangles opposés, l'icône « plein écran » de macOS.
            let fill = Color32::from_black_alpha(150);
            let s = r * 1.15;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    c + Vec2::new(-s, -s),
                    c + Vec2::new(s * 0.45, -s),
                    c + Vec2::new(-s, s * 0.45),
                ],
                fill,
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![
                    c + Vec2::new(s, s),
                    c + Vec2::new(-s * 0.45, s),
                    c + Vec2::new(s, -s * 0.45),
                ],
                fill,
                Stroke::NONE,
            ));
        }
    }
}

/// Dessine les trois pastilles à la position courante et applique le clic.
pub fn traffic_lights(ui: &mut egui::Ui) -> Option<Light> {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(WIDTH, DOT + 4.), Sense::hover());
    let ctx = ui.ctx().clone();
    let active = ctx.input(|i| i.viewport().focused.unwrap_or(true));
    let group_hovered = ui.rect_contains_pointer(rect.expand(2.));
    let painter = ui.painter_at(rect.expand(2.));
    let mut clicked = None;
    for (i, light) in [Light::Close, Light::Minimize, Light::Zoom]
        .into_iter()
        .enumerate()
    {
        let c = Pos2::new(
            rect.left() + DOT / 2. + i as f32 * (DOT + GAP),
            rect.center().y,
        );
        let hit = Rect::from_center_size(c, Vec2::splat(DOT + GAP / 2.));
        let response = ui
            .interact(hit, ui.scope_id().with(("feu", i)), Sense::click())
            .on_hover_text(match light {
                Light::Close => t!("Fermer", "Close"),
                Light::Minimize => t!("Réduire", "Minimize"),
                Light::Zoom => t!("Agrandir", "Maximize"),
            });
        let (fill, rim) = color(light, active || group_hovered);
        let fill = if response.is_pointer_button_down_on() {
            rim
        } else {
            fill
        };
        painter.circle(c, DOT / 2., fill, Stroke::new(0.6, rim));
        if group_hovered {
            glyph(&painter, light, c);
        }
        if response.clicked() {
            clicked = Some(light);
        }
    }
    match clicked {
        Some(Light::Close) => ctx.send_viewport_cmd(ViewportCommand::Close),
        Some(Light::Minimize) => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
        Some(Light::Zoom) => toggle_maximized(&ctx),
        None => {}
    }
    clicked
}

fn toggle_maximized(ctx: &egui::Context) {
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
}

/// Zone de barre de titre : glisser déplace la fenêtre, double-clic l'agrandit.
/// À appeler avant d'y placer des boutons, qui restent prioritaires.
pub fn drag_area(ui: &egui::Ui, rect: Rect, id: &str) {
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click_and_drag());
    if response.double_clicked() {
        toggle_maximized(ui.ctx());
    } else if response.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// Bord ou coin sous le pointeur, pour une fenêtre de taille `size`.
pub fn edge(pos: Pos2, size: Vec2) -> Option<ResizeDirection> {
    let (l, r) = (pos.x <= EDGE, pos.x >= size.x - EDGE);
    let (t, b) = (pos.y <= EDGE, pos.y >= size.y - EDGE);
    Some(match (l, r, t, b) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (_, true, true, _) => ResizeDirection::NorthEast,
        (true, _, _, true) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::West,
        (_, true, ..) => ResizeDirection::East,
        (_, _, true, _) => ResizeDirection::North,
        (_, _, _, true) => ResizeDirection::South,
        _ => return None,
    })
}

/// Redimensionnement par les bords, hors plein écran.
pub fn resize_edges(ctx: &egui::Context) {
    let (maximized, pointer, size, pressed) = ctx.input(|i| {
        (
            i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false),
            i.pointer.hover_pos(),
            i.content_rect().size(),
            i.pointer.primary_pressed(),
        )
    });
    if maximized {
        return;
    }
    let Some(direction) = pointer.and_then(|p| edge(p, size)) else {
        return;
    };
    ctx.set_cursor_icon(match direction {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    });
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bords_et_coins() {
        let size = Vec2::new(800., 600.);
        assert_eq!(
            edge(Pos2::new(2., 2.), size),
            Some(ResizeDirection::NorthWest)
        );
        assert_eq!(
            edge(Pos2::new(798., 300.), size),
            Some(ResizeDirection::East)
        );
        assert_eq!(
            edge(Pos2::new(400., 599.), size),
            Some(ResizeDirection::South)
        );
        assert_eq!(edge(Pos2::new(400., 300.), size), None);
    }
}
