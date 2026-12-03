//! Explorer's New › Local Slides Presentation (Windows): the MSI installs
//! `packaging/windows/new-presentation.pptx` and points the `.pptx` ShellNew entry of the
//! `LocalSlides.Presentation` ProgId at it. Explorer copies that file as is, so it has to be a valid,
//! empty presentation this reader opens: one title slide, in the app's default size.

const TEMPLATE: &[u8] = include_bytes!("../../../packaging/windows/new-presentation.pptx");
const WXS: &str = include_str!("../../../packaging/windows/localslides.wxs");

#[test]
fn the_new_presentation_template_opens_with_one_empty_slide() {
    let p = localslides_pptx::import(TEMPLATE).expect("the New-menu template opens");
    assert_eq!(p.slides.len(), 1, "the template has one slide");
    assert_eq!(p.slide_size, localslides_model::defaults::WIDE, "the slide has the size of File › New");
    for shape in &p.slides[0].shapes {
        let text = shape.text.as_ref().map(|t| t.text()).unwrap_or_default();
        assert_eq!(text.trim(), "", "{} holds text", shape.name);
        assert!(shape.ph.is_some(), "{} is not an empty placeholder", shape.name);
    }
}

#[test]
fn the_template_carries_no_author_or_date() {
    let p = localslides_pptx::import(TEMPLATE).expect("the New-menu template opens");
    assert_eq!(p.props, localslides_model::Properties::default(), "the template's properties are empty");
    let raw = String::from_utf8_lossy(TEMPLATE);
    for leak in ["Local Slides User", "dcterms:created", "dcterms:modified", "lastModifiedBy"] {
        assert!(!raw.contains(leak), "the template holds {leak:?}");
    }
}

#[test]
fn the_installer_registers_the_new_menu_entry() {
    for needle in [
        r#"Key="Software\Classes\.pptx\LocalSlides.Presentation\ShellNew" Name="FileName" Value="[#LocalSlidesNewPresentation]""#,
        r#"<File Id="LocalSlidesNewPresentation" Source="$(sys.SOURCEFILEDIR)new-presentation.pptx""#,
        // Explorer names the New entry after the ProgId's description.
        r#"<ProgId Id="LocalSlides.Presentation" Description="Local Slides Presentation""#,
    ] {
        assert!(WXS.contains(needle), "localslides.wxs lacks {needle}");
    }
}

/// Explorer only reads the ShellNew of the extension's own class, so the installer makes
/// LocalSlides.Presentation the `.pptx` class, saves the one it replaces and gives it back on uninstall.
#[test]
fn the_installer_takes_pptx_and_gives_it_back() {
    for needle in [
        r#"<RegistryValue Root="HKMU" Key="Software\Classes\.pptx" Value="LocalSlides.Presentation" Type="string" />"#,
        r#"<RegistryValue Root="HKMU" Key="Software\Anon5T4R\LocalSlides" Name="PptxPreviousClass" Value="[PPTXPREVIOUS]" Type="string" />"#,
        r#"<Custom Action="RestorePptxClassMachine" After="RemoveRegistryValues""#,
        r#"<Custom Action="RestorePptxClassUser" After="RestorePptxClassMachine""#,
        r#"add &quot;HKLM\Software\Classes\.pptx&quot; /ve /t REG_SZ /d &quot;[PPTXPREVIOUS]&quot;"#,
        r#"add &quot;HKCU\Software\Classes\.pptx&quot; /ve /t REG_SZ /d &quot;[PPTXPREVIOUS]&quot;"#,
    ] {
        assert!(WXS.contains(needle), "localslides.wxs lacks {needle}");
    }
    // An upgrade must never save LocalSlides.Presentation itself as the class to give back.
    assert_eq!(WXS.matches(r#"&lt;&gt; &quot;LocalSlides.Presentation&quot;"#).count(), 2, "both scopes skip their own class");
    // Restoring happens on a real uninstall only, not in the removal half of an upgrade.
    assert_eq!(WXS.matches(r#"REMOVE ~= &quot;ALL&quot; AND NOT UPGRADINGPRODUCTCODE AND PPTXPREVIOUS"#).count(), 2);
}
