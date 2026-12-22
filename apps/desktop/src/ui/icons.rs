//! Petits pictogrammes vectoriels tracés dans une grille de 20 points.
use carnet_core::t;
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke, pos2, vec2};

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Book,
    Sidebar,
    Home,
    Note,
    Folder,
    Settings,
    Search,
    Calendar,
    Mic,
    Speaker,
    Wave,
    Arrow,
    Close,
}

pub(super) fn draw(p: &Painter, icon: Icon, center: Pos2, size: f32, ink: Color32) {
    let k = size / 20.;
    let pt = |x: f32, y: f32| center + vec2(x - 10., y - 10.) * k;
    let stroke = Stroke::new((1.45 * k).max(1.), ink);
    let path = |points: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            points.iter().map(|&(x, y)| pt(x, y)).collect(),
            stroke,
        ));
    };
    let outline = |x, y, w, h, r| {
        p.rect_stroke(
            Rect::from_min_size(pt(x, y), vec2(w, h) * k),
            r,
            stroke,
            egui::StrokeKind::Middle,
        );
    };
    match icon {
        Icon::Book => {
            p.rect_filled(
                Rect::from_two_pos(pt(1., 0.), pt(19., 20.)),
                5.,
                Color32::from_rgb(196, 221, 111),
            );
            p.rect_filled(
                Rect::from_two_pos(pt(5., 3.), pt(6.4, 17.)),
                1.,
                Color32::from_rgb(55, 70, 19),
            );
            p.rect_filled(
                Rect::from_two_pos(pt(9., 6.), pt(16., 7.5)),
                1.,
                Color32::from_rgb(55, 70, 19),
            );
            p.rect_filled(
                Rect::from_two_pos(pt(9., 10.), pt(14., 11.5)),
                1.,
                Color32::from_rgb(55, 70, 19),
            );
        }
        Icon::Sidebar => {
            outline(1.5, 3., 17., 14., 3.);
            path(&[(7., 3.), (7., 17.)]);
        }
        Icon::Home => path(&[
            (2.5, 8.5),
            (10., 2.),
            (17.5, 8.5),
            (17.5, 17.),
            (12.5, 17.),
            (12.5, 11.),
            (7.5, 11.),
            (7.5, 17.),
            (2.5, 17.),
            (2.5, 8.5),
        ]),
        Icon::Note => {
            path(&[
                (4., 2.),
                (12., 2.),
                (16., 6.),
                (16., 18.),
                (4., 18.),
                (4., 2.),
            ]);
            path(&[(12., 2.), (12., 6.), (16., 6.)]);
            path(&[(7., 10.), (13., 10.)]);
            path(&[(7., 13.), (11., 13.)]);
        }
        Icon::Folder => {
            path(&[
                (2., 4.),
                (8., 4.),
                (10., 6.),
                (18., 6.),
                (18., 16.),
                (2., 16.),
                (2., 4.),
            ]);
            path(&[(2., 8.5), (18., 8.5)]);
        }
        Icon::Settings => {
            for (x, y) in [(7., 5.), (13., 10.), (8., 15.)] {
                path(&[(2., y), (x - 2., y)]);
                path(&[(x + 2., y), (18., y)]);
                p.circle_stroke(pt(x, y), 1.85 * k, stroke);
            }
        }
        Icon::Search => {
            p.circle_stroke(pt(8., 8.), 5.8 * k, stroke);
            path(&[(12.3, 12.3), (17.5, 17.5)]);
        }
        Icon::Calendar => {
            outline(2., 4., 16., 14., 2.);
            path(&[(2., 8.), (18., 8.)]);
            for x in [6., 14.] {
                path(&[(x, 1.5), (x, 6.)]);
            }
        }
        Icon::Mic => {
            outline(7., 1.5, 6., 11., 4.);
            path(&[
                (4., 9.),
                (4.5, 12.),
                (6.5, 14.5),
                (10., 15.5),
                (13.5, 14.5),
                (15.5, 12.),
                (16., 9.),
            ]);
            path(&[(10., 15.5), (10., 18.5)]);
            path(&[(7., 18.5), (13., 18.5)]);
        }
        Icon::Speaker => {
            path(&[
                (1.5, 7.),
                (5., 7.),
                (10., 3.),
                (10., 17.),
                (5., 13.),
                (1.5, 13.),
                (1.5, 7.),
            ]);
            path(&[(13., 7.), (14., 8.5), (14., 11.5), (13., 13.)]);
            path(&[(15.5, 4.), (17., 6.), (18., 10.), (17., 14.), (15.5, 16.)]);
        }
        Icon::Wave => {
            for (x, h) in [(2., 2.), (6., 5.), (10., 8.), (14., 4.), (18., 2.)] {
                path(&[(x, 10. - h), (x, 10. + h)]);
            }
        }
        Icon::Arrow => {
            path(&[(3., 10.), (17., 10.)]);
            path(&[(11., 4.), (17., 10.), (11., 16.)]);
        }
        Icon::Close => {
            path(&[(5., 5.), (15., 15.)]);
            path(&[(15., 5.), (5., 15.)]);
        }
    }
}

pub(super) fn inline(ui: &mut egui::Ui, icon: Icon, size: f32, ink: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    draw(ui.painter(), icon, rect.center(), size, ink);
}

/// Bouton rond à pictogramme, sans texte : la police n'a pas à contenir le symbole.
pub(super) fn icon_button(ui: &mut egui::Ui, icon: Icon, hint: &str) -> egui::Response {
    let p = super::theme::palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(28., 28.), egui::Sense::click());
    if response.hovered() {
        ui.painter().circle_filled(rect.center(), 14., p.rule);
    }
    draw(
        ui.painter(),
        icon,
        rect.center(),
        16.,
        if response.hovered() { p.ink } else { p.muted },
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint)
}

pub(super) fn toggle_sidebar(ui: &mut egui::Ui) -> bool {
    let p = super::theme::palette(ui.ctx());
    let button = ui
        .add(egui::Button::new("").min_size(vec2(30., 30.)))
        .on_hover_text(t!(
            "Afficher ou masquer la barre latérale",
            "Show or hide the sidebar"
        ));
    draw(
        ui.painter(),
        Icon::Sidebar,
        pos2(button.rect.center().x, button.rect.center().y),
        18.,
        p.muted,
    );
    button.clicked()
}
