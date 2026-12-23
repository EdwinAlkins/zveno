//! E01 · identité visuelle du carnet : « papier et encre ».
//!
//! Principes : le contenu d'abord, une seule couleur d'accent, le rouge réservé à
//! l'enregistrement et aux erreurs, des surfaces calmes sans cadres, une hiérarchie portée par
//! la taille et la graisse plutôt que par la couleur. Thèmes clair et sombre suivant le système.
//! Palette et choix propres au carnet : aucune reprise de Granola ni d'Apple.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle};

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// Fond de la note : papier.
    pub paper: Color32,
    /// Fond des colonnes latérales, un ton en dessous.
    pub side: Color32,
    /// Champs et menus.
    pub surface: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub rule: Color32,
    /// Encre d'accent : liens, sélection, action principale.
    pub accent: Color32,
    pub accent_soft: Color32,
    /// Enregistrement en cours et erreurs uniquement.
    pub signal: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const LIGHT: Palette = Palette {
    paper: rgb(0xF9F9F5),
    side: rgb(0xF0F0EA),
    surface: rgb(0xFFFFFF),
    ink: rgb(0x272923),
    muted: rgb(0x62655C),
    rule: rgb(0xE2E3DB),
    accent: rgb(0x506812),
    accent_soft: rgb(0xE2EBCD),
    signal: rgb(0xB8322A),
};

pub const DARK: Palette = Palette {
    paper: rgb(0x1C1E1B),
    side: rgb(0x242722),
    surface: rgb(0x2C302A),
    ink: rgb(0xECEAE4),
    muted: rgb(0xB7BBAD),
    rule: rgb(0x3D4139),
    accent: rgb(0xC1DB7B),
    accent_soft: rgb(0x394827),
    signal: rgb(0xFF9188),
};

/// Échelle typographique, en points egui.
pub const TITLE: f32 = 32.0;
pub const BODY: f32 = 16.0;
pub const UI: f32 = 14.0;
pub const SMALL: f32 = 12.5;
/// Texte secondaire : explications, réponses de l'assistant, états.
pub const SECONDARY: f32 = 13.0;
/// Largeur de lecture confortable de la note, environ 70 caractères.
pub const MEASURE: f32 = 704.0;
/// Largeur de lecture maximale sur grand écran, environ 105 caractères.
pub const MEASURE_WIDE: f32 = 1040.0;
/// Place réservée à droite du texte pour la barre de défilement, qui flotte sinon dessus.
pub const SCROLL_GUTTER: f32 = 14.0;

/// Largeur de la colonne de la note, marges de 24 pt comprises. Confortable en petite
/// fenêtre ; sur grand écran, elle grandit avec la fenêtre (deux tiers) jusqu'à
/// `MEASURE_WIDE`, pour ne pas laisser de grands vides de part et d'autre.
pub fn column_width(available: f32) -> f32 {
    let text = (available * 0.66).clamp(MEASURE, MEASURE_WIDE);
    available.min(text + 48.0)
}

/// Famille grasse, pour les titres. Repli sur la famille normale si la police manque.
pub fn strong_family() -> FontFamily {
    FontFamily::Name("fort".into())
}

pub fn title(ui: &egui::Ui, size: f32) -> FontId {
    let mut font = ui
        .style()
        .text_styles
        .get(&TextStyle::Name("titre".into()))
        .cloned()
        .unwrap_or_else(|| FontId::proportional(size));
    font.size = size;
    font
}

pub fn palette(ctx: &egui::Context) -> Palette {
    if ctx.theme() == egui::Theme::Dark {
        DARK
    } else {
        LIGHT
    }
}

/// Installe polices, tailles et couleurs pour les deux thèmes. `forced` impose un thème
/// (captures, réglage), sinon le carnet suit le système.
pub fn install(ctx: &egui::Context, forced: Option<egui::Theme>) {
    ctx.set_fonts(fonts());
    for (theme, colors) in [(egui::Theme::Light, LIGHT), (egui::Theme::Dark, DARK)] {
        ctx.style_mut_of(theme, |style| {
            apply(style, &colors, theme == egui::Theme::Dark)
        });
    }
    ctx.set_theme(match forced {
        Some(theme) => egui::ThemePreference::from(theme),
        None => egui::ThemePreference::System,
    });
}

/// Polices du système si présentes (Noto Sans, Ubuntu), sinon celles d'egui. Rien n'est
/// téléchargé ni embarqué : l'empaquetage (V01) choisira une police libre à fournir.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    // Dernier recours pour les flèches, absentes des polices de texte.
    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
        family.push("Hack".into());
    }
    let candidates = [
        (
            "texte",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            false,
        ),
        (
            "texte",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
            false,
        ),
        (
            "fort",
            "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
            true,
        ),
        (
            "fort",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-M.ttf",
            true,
        ),
    ];
    let mut regular = None;
    let mut bold = None;
    for (role, path, is_bold) in candidates {
        let slot = if is_bold { &mut bold } else { &mut regular };
        if slot.is_some() {
            continue;
        }
        if let Ok(bytes) = std::fs::read(path) {
            let name = format!("{role}-{path}");
            fonts
                .font_data
                .insert(name.clone(), FontData::from_owned(bytes).into());
            *slot = Some(name);
        }
    }
    let proportional = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Some(name) = &regular {
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, name.clone());
    }
    let mut strong = proportional;
    if let Some(name) = bold.or(regular) {
        strong.insert(0, name);
    }
    fonts.families.insert(strong_family(), strong);
    let mut display = fonts.families[&FontFamily::Proportional].clone();
    for path in [
        "/usr/share/fonts/truetype/noto/NotoSerif-Regular.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSerif-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("livre".into(), FontData::from_owned(bytes).into());
            display.insert(0, "livre".into());
            break;
        }
    }
    fonts
        .families
        .insert(FontFamily::Name("livre".into()), display);
    fonts
}

fn apply(style: &mut egui::Style, p: &Palette, dark: bool) {
    use FontFamily::{Monospace, Proportional};
    style.text_styles = [
        (TextStyle::Heading, FontId::new(21., strong_family())),
        (
            TextStyle::Name("titre".into()),
            FontId::new(TITLE, FontFamily::Name("livre".into())),
        ),
        (TextStyle::Body, FontId::new(BODY, Proportional)),
        (TextStyle::Button, FontId::new(UI, Proportional)),
        (TextStyle::Small, FontId::new(SMALL, Proportional)),
        (TextStyle::Monospace, FontId::new(UI, Monospace)),
    ]
    .into();
    let spacing = &mut style.spacing;
    spacing.item_spacing = egui::vec2(8.0, 6.0);
    spacing.button_padding = egui::vec2(10.0, 5.0);
    spacing.interact_size.y = 28.0;
    spacing.window_margin = egui::Margin::same(16);
    spacing.menu_margin = egui::Margin::same(8);

    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.override_text_color = Some(p.ink);
    v.weak_text_color = Some(p.muted);
    v.panel_fill = p.paper;
    v.window_fill = p.surface;
    v.extreme_bg_color = p.surface;
    v.faint_bg_color = p.side;
    v.hyperlink_color = p.accent;
    v.error_fg_color = p.signal;
    v.warn_fg_color = p.signal;
    v.selection.bg_fill = p.accent_soft;
    v.selection.stroke = egui::Stroke::new(1.0, p.accent);
    v.window_stroke = egui::Stroke::new(1.0, p.rule);
    v.window_corner_radius = egui::CornerRadius::same(12);
    v.menu_corner_radius = egui::CornerRadius::same(10);
    v.window_shadow = egui::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 90 } else { 28 }),
    };
    v.popup_shadow = v.window_shadow;
    v.text_cursor.stroke = egui::Stroke::new(2.0, p.accent);
    let radius = egui::CornerRadius::same(7);
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = egui::Stroke::new(1.0, p.rule);
    w.noninteractive.fg_stroke = egui::Stroke::new(1.0, p.ink);
    for (state, fill, text) in [
        (&mut w.inactive, Color32::TRANSPARENT, p.ink),
        (&mut w.hovered, p.rule, p.ink),
        (&mut w.active, p.accent_soft, p.ink),
        (&mut w.open, p.rule, p.ink),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        // Même épaisseur dans chaque état : egui la déduit des marges, et un bouton dont le
        // filet n'existe que survolé change de taille sous la souris.
        state.bg_stroke = egui::Stroke::new(1.0, Color32::TRANSPARENT);
        state.fg_stroke = egui::Stroke::new(1.0, text);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    w.hovered.bg_stroke = egui::Stroke::new(1.0, p.rule);
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    style.visuals = v;
}

/// Contraste WCAG 2.x entre deux couleurs opaques, de 1 à 21.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    fn luminance(c: Color32) -> f32 {
        let channel = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Bandeau pleine largeur sous la barre du haut (alerte, proposition, rappel).
pub fn banner(
    ui: &mut egui::Ui,
    id: &'static str,
    fill: egui::Color32,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::Panel::top(id)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                // Fond translucide posé sur le papier, pas sur le noir de la fenêtre.
                .fill(palette(ui.ctx()).paper.blend(fill))
                .inner_margin(egui::Margin::symmetric(14, 6)),
        )
        .show(ui, add);
}

/// Panneau de droite à largeur réglable : verbatim ou relecture.
pub fn side_panel(
    ui: &mut egui::Ui,
    id: &'static str,
    width: f32,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::Panel::right(id)
        .resizable(true)
        .default_size(width)
        .min_size(250.0)
        .max_size(ui.available_width() * 0.6)
        .frame(
            egui::Frame::new()
                .fill(palette(ui.ctx()).side)
                .inner_margin(egui::Margin::same(12)),
        )
        .show(ui, add);
}

/// Texte discret d'une ligne ou d'un paragraphe : explication, état, repère.
pub fn muted(ui: &mut egui::Ui, text: impl Into<String>, size: f32) -> egui::Response {
    let color = palette(ui.ctx()).muted;
    ui.label(egui::RichText::new(text).size(size).color(color))
}

/// Action principale d'une zone (une seule par zone) : fond d'accent doux et contour d'accent.
pub fn primary(ui: &egui::Ui, text: &str) -> egui::Button<'static> {
    let p = palette(ui.ctx());
    egui::Button::new(egui::RichText::new(text.to_owned()).color(p.ink).strong())
        .fill(p.accent_soft)
        .stroke(egui::Stroke::new(1., p.accent))
        .corner_radius(14.)
        .min_size(egui::vec2(0., 30.))
}

/// Action secondaire : fond de champ et contour discret.
pub fn secondary(ui: &egui::Ui, text: &str) -> egui::Button<'static> {
    let p = palette(ui.ctx());
    egui::Button::new(egui::RichText::new(text.to_owned()).color(p.ink))
        .fill(p.surface)
        .stroke(egui::Stroke::new(1., p.rule))
        .corner_radius(14.)
        .min_size(egui::vec2(0., 28.))
}

/// Case à cocher. Le thème laisse les boutons au repos transparents : la case garde son
/// contour, même décochée.
pub fn checkbox(ui: &mut egui::Ui, enabled: bool, value: &mut bool, label: &str) -> egui::Response {
    let p = palette(ui.ctx());
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.bg_stroke = egui::Stroke::new(1.0, p.muted);
        w.inactive.bg_fill = if *value { p.accent_soft } else { p.surface };
        w.hovered.bg_stroke = egui::Stroke::new(1.0, p.accent);
        w.active.bg_stroke = w.hovered.bg_stroke;
        ui.add_enabled(enabled, egui::Checkbox::new(value, label))
    })
    .inner
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// « ? » discret : l'explication s'affiche au survol, ou au clavier.
pub fn help(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let p = palette(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(egui::vec2(20., 20.), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    let on = response.hovered() || response.has_focus();
    let ink = if on { p.accent } else { p.muted };
    ui.painter()
        .circle_stroke(rect.center(), 8., egui::Stroke::new(1., ink));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "?",
        egui::FontId::proportional(12.),
        ink,
    );
    let show = |ui: &mut egui::Ui| {
        ui.set_max_width(320.);
        ui.label(egui::RichText::new(text).size(14.));
    };
    if response.has_focus() {
        response.show_tooltip_ui(show);
        response
    } else {
        response
            .on_hover_cursor(egui::CursorIcon::Help)
            .on_hover_ui(show)
    }
}

/// Titre d'une section des Réglages, avec son explication derrière un « ? ».
pub fn section(ui: &mut egui::Ui, title: &str, explanation: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).font(self::title(ui, 24.)));
        if !explanation.is_empty() {
            help(ui, explanation);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un caractère absent des polices s'affiche comme un carré.
    #[test]
    fn symboles_de_l_interface_presents_dans_les_polices() {
        let ctx = egui::Context::default();
        install(&ctx, Some(egui::Theme::Light));
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .drop_without_applying_deltas();
        for family in [
            FontFamily::Proportional,
            strong_family(),
            FontFamily::Name("livre".into()),
        ] {
            let font = FontId::new(14., family);
            let missing: String = "•‹›→↗−⚠€·…«»📄📅✅🎉👍"
                .chars()
                .filter(|c| !ctx.fonts_mut(|f| f.has_glyph(&font, *c)))
                .collect();
            assert_eq!(missing, "", "{font:?}");
        }
    }

    #[test]
    fn explication_cachee_puis_visible_au_clavier() {
        let ctx = egui::Context::default();
        install(&ctx, Some(egui::Theme::Light));
        let shown = |focus: bool| {
            let mut found = false;
            for _ in 0..4 {
                let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    ui.label("Titre");
                    let response = help(ui, "Explication longue");
                    if focus {
                        response.request_focus();
                    }
                });
                found = out.shapes.iter().any(|s| {
                    matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Explication longue")
                });
                out.drop_without_applying_deltas();
            }
            found
        };
        assert!(!shown(false));
        assert!(shown(true));
    }

    #[test]
    fn contrastes_wcag_aa_dans_les_deux_themes() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        for (name, p) in [("clair", LIGHT), ("sombre", DARK)] {
            for (role, fg) in [
                ("texte", p.ink),
                ("secondaire", p.muted),
                ("accent", p.accent),
                ("signal", p.signal),
            ] {
                for (ground, bg) in [("papier", p.paper), ("côté", p.side), ("champ", p.surface)]
                {
                    let ratio = contrast(fg, bg);
                    assert!(ratio >= 4.5, "{name} · {role} sur {ground} : {ratio:.2}");
                }
            }
            // Texte sur la sélection et sur le survol.
            assert!(contrast(p.ink, p.accent_soft) >= 4.5, "{name} · sélection");
            assert!(contrast(p.ink, p.rule) >= 4.5, "{name} · survol");
        }
    }

    /// Survoler ou presser un bouton ne déplace ni lui ni ses voisins, et montre la main.
    #[test]
    fn boutons_immobiles_au_survol_avec_la_main() {
        type Make = fn(&egui::Ui) -> egui::Button<'static>;
        let kinds: [(&str, Make); 6] = [
            ("principal", |ui| primary(ui, "Rejoindre Google Meet")),
            ("secondaire", |ui| secondary(ui, "Préparer la note")),
            ("simple", |_| egui::Button::new("Aujourd’hui")),
            ("petit", |_| egui::Button::new("Changer…").small()),
            ("rempli", |_| egui::Button::new("Tester").fill(Color32::RED)),
            ("sans cadre", |_| egui::Button::new("Lien").frame(false)),
        ];
        let mut failures = Vec::new();
        for (name, make) in kinds {
            let ctx = egui::Context::default();
            install(&ctx, Some(egui::Theme::Light));
            let frame = |events: Vec<egui::Event>| {
                let mut rects = Vec::new();
                let input = crate::testing::screen(600., 200., events);
                let out = ctx.run_ui(input, |ui| {
                    ui.horizontal(|ui| {
                        rects.push(ui.add(make(ui)).rect);
                        rects.push(ui.label("Voisin").rect);
                    });
                    rects.push(ui.label("Dessous").rect);
                });
                let texts: Vec<_> = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) => Some(t.pos),
                        _ => None,
                    })
                    .collect();
                let cursor = out.platform_output.cursor_icon;
                out.drop_without_applying_deltas();
                (rects, texts, cursor)
            };
            frame(vec![]);
            let rest = frame(vec![]);
            let at = rest.0[0].center();
            frame(vec![egui::Event::PointerMoved(at)]);
            let hover = frame(vec![]);
            frame(vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }]);
            let pressed = frame(vec![]);
            for (state, seen) in [("survolé", &hover), ("pressé", &pressed)] {
                if (&seen.0, &seen.1) != (&rest.0, &rest.1) {
                    failures.push(format!(
                        "{name} {state} : largeur {} au lieu de {}",
                        seen.0[0].width(),
                        rest.0[0].width()
                    ));
                }
                if seen.2 != egui::CursorIcon::PointingHand {
                    failures.push(format!("{name} {state} : curseur {:?}", seen.2));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn installation_sans_police_systeme_ne_panique_pas() {
        let ctx = egui::Context::default();
        install(&ctx, Some(egui::Theme::Dark));
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        install(&ctx, Some(egui::Theme::Light));
        assert_eq!(ctx.theme(), egui::Theme::Light);
        assert_eq!(palette(&ctx).paper, LIGHT.paper);
    }
}
