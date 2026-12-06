//! Branded transactional e-mail. One layout, rendered as HTML (table-based with inline styles,
//! which is what mail clients actually support) plus a plain-text alternative.
//!
//! Every value that can contain user-controlled text (names, user agents) is HTML-escaped.

const GREEN: &str = "#27ae60";
const GREEN_DARK: &str = "#219a52";
const INK: &str = "#1f2933";
const MUTED: &str = "#6b7785";
const BG: &str = "#f3f7f4";

pub struct Email {
    /// Hidden inbox-preview line.
    pub preheader: String,
    pub heading: String,
    pub paragraphs: Vec<String>,
    /// Label/value rows shown in a small table (e.g. device details).
    pub details: Vec<(String, String)>,
    pub button: Option<(String, String)>,
    pub footnote: Option<String>,
}

pub fn escape(s: &str) -> String {
    s.chars().fold(String::with_capacity(s.len()), |mut o, c| {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
        o
    })
}

impl Email {
    pub fn text(&self) -> String {
        let mut t = format!("{}\n\n", self.heading);
        for p in &self.paragraphs {
            t.push_str(p);
            t.push_str("\n\n");
        }
        for (k, v) in &self.details {
            t.push_str(&format!("{k}: {v}\n"));
        }
        if !self.details.is_empty() {
            t.push('\n');
        }
        if let Some((label, url)) = &self.button {
            t.push_str(&format!("{label}:\n{url}\n\n"));
        }
        if let Some(f) = &self.footnote {
            t.push_str(f);
            t.push_str("\n\n");
        }
        t.push_str("SocraSeek: questions, not summaries.\n");
        t
    }

    /// `site` is the public frontend URL (used for the logo and the footer link).
    pub fn html(&self, site: &str) -> String {
        let site = site.trim_end_matches('/');
        let mut body = String::new();
        body.push_str(&format!(
            r#"<h1 style="margin:0 0 16px;font-size:24px;line-height:1.3;color:{INK};font-weight:700;">{}</h1>"#,
            escape(&self.heading)
        ));
        for p in &self.paragraphs {
            body.push_str(&format!(
                r#"<p style="margin:0 0 16px;font-size:16px;line-height:1.6;color:{INK};">{}</p>"#,
                escape(p).replace('\n', "<br>")
            ));
        }
        if !self.details.is_empty() {
            body.push_str(&format!(
                r#"<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="margin:4px 0 20px;background:{BG};border-radius:8px;"><tr><td style="padding:14px 16px;">"#
            ));
            for (k, v) in &self.details {
                body.push_str(&format!(
                    r#"<div style="font-size:14px;line-height:1.7;color:{INK};"><span style="color:{MUTED};">{}:</span> {}</div>"#,
                    escape(k),
                    escape(v)
                ));
            }
            body.push_str("</td></tr></table>");
        }
        if let Some((label, url)) = &self.button {
            let url = escape(url);
            body.push_str(&format!(
                r#"<table role="presentation" cellpadding="0" cellspacing="0" style="margin:8px 0 22px;"><tr><td style="background:{GREEN};border-radius:8px;"><a href="{url}" style="display:inline-block;padding:14px 28px;font-size:16px;font-weight:700;color:#ffffff;text-decoration:none;border-radius:8px;">{}</a></td></tr></table>"#,
                escape(label)
            ));
            body.push_str(&format!(
                r#"<p style="margin:0 0 8px;font-size:13px;line-height:1.5;color:{MUTED};">Button not working? Copy this link into your browser:</p><p style="margin:0 0 20px;font-size:13px;line-height:1.5;word-break:break-all;"><a href="{url}" style="color:{GREEN_DARK};">{url}</a></p>"#
            ));
        }
        if let Some(f) = &self.footnote {
            body.push_str(&format!(
                r#"<p style="margin:0;font-size:14px;line-height:1.6;color:{MUTED};">{}</p>"#,
                escape(f)
            ));
        }

        format!(
            r##"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light"><title>{title}</title></head>
<body style="margin:0;padding:0;background:{BG};">
<div style="display:none;max-height:0;overflow:hidden;opacity:0;color:transparent;">{pre}</div>
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="background:{BG};"><tr><td align="center" style="padding:28px 12px;">
  <table role="presentation" width="560" cellpadding="0" cellspacing="0" style="width:100%;max-width:560px;background:#ffffff;border-radius:14px;overflow:hidden;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;">
    <tr><td style="height:6px;background:{GREEN};font-size:0;line-height:0;">&nbsp;</td></tr>
    <tr><td style="padding:26px 32px 4px;">
      <table role="presentation" cellpadding="0" cellspacing="0"><tr>
        <td style="padding-right:10px;"><img src="{site}/logo.png" width="36" height="36" alt="" style="display:block;border:0;border-radius:6px;"></td>
        <td style="font-size:22px;font-weight:800;color:{GREEN};letter-spacing:-0.3px;">SocraSeek</td>
      </tr></table>
    </td></tr>
    <tr><td style="padding:22px 32px 30px;">{body}</td></tr>
    <tr><td style="padding:18px 32px 26px;border-top:1px solid #e6ece8;font-size:12px;line-height:1.6;color:{MUTED};">
      <strong style="color:{INK};">Questions, not summaries.</strong> SocraSeek turns your notes into questions you answer until you actually know them.<br>
      <a href="{site}" style="color:{GREEN_DARK};text-decoration:none;">{site_label}</a>
    </td></tr>
  </table>
  <p style="margin:14px 0 0;font-size:11px;color:{MUTED};font-family:Arial,sans-serif;">You received this because of activity on your SocraSeek account.</p>
</td></tr></table>
</body></html>"##,
            title = escape(&self.heading),
            pre = escape(&self.preheader),
            site_label = escape(site.trim_start_matches("https://").trim_start_matches("http://")),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Email {
        Email {
            preheader: "pre".into(),
            heading: "Hello <b>".into(),
            paragraphs: vec!["Line one\nline two & more".into()],
            details: vec![("Device".into(), "<script>alert(1)</script>".into())],
            button: Some(("Verify".into(), "https://x.test/v?t=a&b=c".into())),
            footnote: Some("Ignore if not you.".into()),
        }
    }

    #[test]
    fn html_escapes_user_text() {
        let h = sample().html("https://www.socraseek.com/");
        assert!(!h.contains("<script>"));
        assert!(h.contains("&lt;script&gt;"));
        assert!(h.contains("Hello &lt;b&gt;"));
        assert!(h.contains("href=\"https://x.test/v?t=a&amp;b=c\""));
        assert!(h.contains("https://www.socraseek.com/logo.png"));
        assert!(h.contains("Line one<br>line two &amp; more"));
    }

    #[test]
    fn text_version_has_link_and_details() {
        let t = sample().text();
        assert!(t.contains("https://x.test/v?t=a&b=c"));
        assert!(t.contains("Device: <script>alert(1)</script>")); // plain text: no markup context
        assert!(t.contains("Ignore if not you."));
    }
}