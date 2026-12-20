use giallo::{HighlightOptions, Registry, ThemeVariant};
fn main() {
    let mut r = Registry::builtin().unwrap();
    r.add_theme_from_bytes(include_bytes!("../themes/code/gruvbox-material-light.json")).unwrap();
    r.add_theme_from_bytes(include_bytes!("../themes/code/gruvbox-material-dark.json")).unwrap();
    r.link_grammars();
    let args: Vec<String> = std::env::args().collect();
    let h = r.highlight(&args[2], &HighlightOptions::new(&args[1], ThemeVariant::Dual{light:"gruvbox-material-light",dark:"gruvbox-material-dark"})).unwrap();
    for t in &h.tokens[0] { println!("{:?} {:?}", t.text, t.style); }
}
