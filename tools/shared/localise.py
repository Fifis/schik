#!/usr/bin/env python3
"""Generate the language pages and the neutral entry of a triad application from its Trunk template.

Synchronised from reconciler/shared/ by sync-shared.sh: edit it there, not in an application's tools/shared/.
Specification: §5.2, §5.3, and §5.6 of reconciler/UNIFY.md.

tools/shared/stamp-build.sh runs it at the end of Trunk's post-build hook, from the application root, after the build
stamp has been written. It reads the staged index.html, in which Trunk has already inserted the hashed asset names,
and writes into the same staging folder:

  <slug>-<locale>.html   one complete page per interface locale, every placeholder replaced;
  index.html             the neutral entry (hreflang x-default): one paragraph and one link per locale, no WebAssembly.

Inputs, all UTF-8 JSON:
  web/i18n/site.json            {"slug", "base" (absolute address ending in /), "locales", "default"}
  web/shared/i18n/<locale>.json  keys shared by the triad (pane labels, footer, locale names)
  web/i18n/<locale>.json         the application's keys; none may repeat a shared key

Catalogues are flat objects, one key per line. A value is a string, or, for runtime messages only, an object of
plural forms ("one", "few", "many", "other") chosen by Intl.PluralRules in shared/i18n.js. Keys beginning with
"msg." are runtime messages: they are embedded, without the prefix, as <script type="application/json" id="messages">.

Placeholders in the template:
  {{key}}        the catalogue string, HTML-escaped (valid in element content and in attribute values)
  {{@locale}}    the locale code
  {{@head}}      content-language, canonical, and the five hreflang alternates (four locales and x-default)
  {{@locales}}   the language links with flags and endonyms; the current page's link has aria-current
  {{@messages}}  the runtime catalogue
  {{@analytics}} Google Analytics (UNIFY §5.6): in release builds unless TRIAD_ANALYTICS=off, otherwise nothing

A key missing from the default locale, an unknown placeholder, or a key absent from the default locale but present in
another fails the build. A translation missing from another locale falls back to the default locale and is listed.
Python standard library only; it runs at build time and adds nothing to the .wasm.
"""

import html
import json
import os
import re
import sys
from pathlib import Path

# Google Analytics of kostyrka.lu (UNIFY §5.6): the standard gtag.js snippet, loaded unconditionally on every page by
# the owner's decision of 2026-12-07. It measures page views; the tools send no events and put no text into addresses.
ANALYTICS_ID = "G-P40MWFRCWN"
ANALYTICS = (
    f'<script async src="https://www.googletagmanager.com/gtag/js?id={ANALYTICS_ID}"></script>\n'
    "  <script>window.dataLayer = window.dataLayer || []; function gtag(){dataLayer.push(arguments);} "
    f"gtag('js', new Date()); gtag('config', '{ANALYTICS_ID}');</script>"
)

# Flags beside the endonyms: decoration only (aria-hidden), drawn inline so that nothing is downloaded. The flag of
# the United Kingdom stands for British English; its 2 : 1 field is cropped to the 3 : 2 box of the others.
FLAGS = {
    "ru": '<svg class="flag" viewBox="0 0 9 6" aria-hidden="true"><path fill="#fff" d="M0 0h9v2H0z"/>'
          '<path fill="#0039a6" d="M0 2h9v2H0z"/><path fill="#d52b1e" d="M0 4h9v2H0z"/></svg>',
    "uk": '<svg class="flag" viewBox="0 0 3 2" aria-hidden="true"><path fill="#0057b7" d="M0 0h3v1H0z"/>'
          '<path fill="#ffd700" d="M0 1h3v1H0z"/></svg>',
    "en": '<svg class="flag" viewBox="0 0 60 30" preserveAspectRatio="xMidYMid slice" aria-hidden="true">'
          '<clipPath id="flag-gb-quarters"><path d="M30 15h30v15zv15H0zH0V0zV0h30z"/></clipPath>'
          '<path fill="#012169" d="M0 0h60v30H0z"/><path stroke="#fff" stroke-width="6" d="M0 0l60 30m0-30L0 30"/>'
          '<path stroke="#c8102e" stroke-width="4" clip-path="url(#flag-gb-quarters)" d="M0 0l60 30m0-30L0 30"/>'
          '<path stroke="#fff" stroke-width="10" d="M30 0v30M0 15h60"/>'
          '<path stroke="#c8102e" stroke-width="6" d="M30 0v30M0 15h60"/></svg>',
    "fr": '<svg class="flag" viewBox="0 0 3 2" aria-hidden="true"><path fill="#002654" d="M0 0h1v2H0z"/>'
          '<path fill="#fff" d="M1 0h1v2H1z"/><path fill="#ce1126" d="M2 0h1v2H2z"/></svg>',
}

# {{key}} or {{@special}}: lower-case letters, digits, and . _ - in key names.
PLACEHOLDER = re.compile(r"\{\{(@?[a-z0-9_.-]+)\}\}")
PLURAL_FORMS = {"zero", "one", "two", "few", "many", "other"}


class BuildError(Exception):
    """A defect in the template or the catalogues: the build stops with this message."""


def main():
    staging = Path(os.environ["TRUNK_STAGING_DIR"])
    release = os.environ.get("TRUNK_PROFILE", "release") == "release"
    analytics = release and os.environ.get("TRIAD_ANALYTICS", "on") != "off"
    site = json.loads(Path("web/i18n/site.json").read_text("utf-8"))
    template = (staging / "index.html").read_text("utf-8")

    catalogues = load_catalogues(site)
    for locale in site["locales"]:
        page = render_page(template, site, catalogues, locale, analytics)
        (staging / page_name(site, locale)).write_text(page, "utf-8")
    (staging / "index.html").write_text(render_entry(template, site, catalogues, analytics), "utf-8")

    written = ", ".join(page_name(site, locale) for locale in site["locales"])
    print(f"localise: wrote {written} and the neutral index.html; analytics {'on' if analytics else 'off'}")


def page_name(site, locale):
    return f"{site['slug']}-{locale}.html"


# ── Catalogues ───────────────────────────────────────────────────────────────────────────────────────────────────

def load_catalogues(site):
    """Merge the shared and the application catalogue of each locale; fill gaps from the default locale."""
    tables = {}
    for locale in site["locales"]:
        table = {}
        for folder in ("web/shared/i18n", "web/i18n"):
            path = Path(folder) / f"{locale}.json"
            if not path.exists():
                continue
            for key, value in json.loads(path.read_text("utf-8")).items():
                if key in table:
                    raise BuildError(f"{path}: key {key} is already defined in the shared catalogue")
                check_value(path, key, value)
                table[key] = value
        tables[locale] = table

    default = tables[site["default"]]
    for locale, table in tables.items():
        unknown = sorted(set(table) - set(default))
        if unknown:
            raise BuildError(f"{locale}: keys absent from the default locale {site['default']}: {', '.join(unknown)}")
        missing = sorted(set(default) - set(table))
        if missing:
            print(f"localise: {locale} falls back to {site['default']} for {', '.join(missing)}", file=sys.stderr)
        tables[locale] = {**default, **table}
    return tables


def check_value(path, key, value):
    if isinstance(value, str):
        return
    if key.startswith("msg.") and isinstance(value, dict) and "other" in value and set(value) <= PLURAL_FORMS \
            and all(isinstance(form, str) for form in value.values()):
        return
    raise BuildError(f"{path}: {key} must be a string (or, for msg.* keys, plural forms including 'other')")


# ── Language pages ───────────────────────────────────────────────────────────────────────────────────────────────

def render_page(template, site, catalogues, locale, analytics):
    table = catalogues[locale]
    url = site["base"] + page_name(site, locale)
    specials = {
        "@locale": locale,
        "@head": "\n  ".join([f'<meta http-equiv="content-language" content="{locale}">',
                              f'<link rel="canonical" href="{url}">'] + alternates(site)),
        "@locales": language_links(site, catalogues, locale),
        "@messages": runtime_messages(table),
        "@analytics": ANALYTICS if analytics else "",
    }

    def replace(match):
        key = match[1]
        if key in specials:
            return specials[key]
        if key not in table or not isinstance(table[key], str):
            raise BuildError(f"index.html: placeholder {{{{{key}}}}} has no string in the {locale} catalogue")
        return html.escape(table[key])

    page = PLACEHOLDER.sub(replace, template)
    if "{{" in page:
        raise BuildError(f"{page_name(site, locale)}: a malformed placeholder remains near "
                         f"{page[page.index('{{'):][:40]!r}")
    return page


def alternates(site):
    """The same five hreflang lines on every page, the entry included: Google and Yandex require the full set."""
    lines = [f'<link rel="alternate" hreflang="{locale}" href="{site["base"]}{page_name(site, locale)}">'
             for locale in site["locales"]]
    lines.append(f'<link rel="alternate" hreflang="x-default" href="{site["base"]}">')
    return lines


def language_links(site, catalogues, current):
    """Ordinary links, which crawlers follow; shared/i18n.js adds the cookie and carries the input over."""
    links = []
    for locale in site["locales"]:
        if locale not in FLAGS:
            raise BuildError(f"no flag is drawn for the locale {locale}")
        marker = ' aria-current="page"' if locale == current else ""
        name = html.escape(catalogues[locale]["locale.name"])
        links.append(f'<a href="{page_name(site, locale)}" hreflang="{locale}" lang="{locale}"{marker}>'
                     f'{FLAGS[locale]} {name}</a>')
    label = html.escape(catalogues[current]["locales.label"])
    return f'<nav class="locales" aria-label="{label}">' + "".join(links) + "</nav>"


def runtime_messages(table):
    messages = {key[len("msg."):]: value for key, value in table.items() if key.startswith("msg.")}
    # "</" is escaped so that no message can close the script element early.
    text = json.dumps(messages, ensure_ascii=False, separators=(",", ":")).replace("</", "<\\/")
    return f'<script type="application/json" id="messages">{text}</script>'


# ── Neutral entry ────────────────────────────────────────────────────────────────────────────────────────────────

def render_entry(template, site, catalogues, analytics):
    """The bare /tools/<slug>/ address: the tool's names, one paragraph per locale in its own language, the links.

    It shares the hashed stylesheets of the language pages but loads no script of the application."""
    default = catalogues[site["default"]]
    names = []
    for locale in site["locales"]:
        if catalogues[locale]["app.name"] not in names:
            names.append(catalogues[locale]["app.name"])
    title = html.escape(" · ".join(names))
    stylesheets = re.findall(r'<link\b[^>]*\brel="stylesheet"[^>]*>', template)

    sections = []
    for locale in site["locales"]:
        table = catalogues[locale]
        sections.append(
            f'    <section class="entry-language" lang="{locale}">\n'
            f'      <p>{html.escape(table["entry"])}</p>\n'
            f'      <p><a href="{page_name(site, locale)}" hreflang="{locale}">{FLAGS[locale]} '
            f'{html.escape(table["locale.name"])}</a></p>\n'
            f'    </section>')

    head = [
        '<meta charset="utf-8">',
        '<meta name="viewport" content="width=device-width, initial-scale=1">',
        f"<title>{title}</title>",
        f'<meta name="description" content="{html.escape(default["entry"])}">',
        f'<link rel="canonical" href="{site["base"]}">',
        *alternates(site),
        *stylesheets,
    ]
    if analytics:
        head.append(ANALYTICS)
    return ("<!DOCTYPE html>\n"
            f'<html lang="{site["default"]}">\n<head>\n  ' + "\n  ".join(head) + "\n</head>\n<body>\n"
            f'  <header class="app-header"><h1>{title}</h1></header>\n'
            "  <main>\n" + "\n".join(sections) + "\n  </main>\n</body>\n</html>\n")


if __name__ == "__main__":
    try:
        main()
    except BuildError as error:
        sys.exit(f"localise: {error}")
