use super::*;

#[test]
fn confirmation_size_rejects_non_terminal() {
    let file = tempfile::tempfile().unwrap();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    let mut size = RealSize(file);
    assert!(size.confirmation_size(&mut terminal).is_err());
}
