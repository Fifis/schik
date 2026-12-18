#!/usr/bin/env python3
"""Generate the language pages and the International page of a triad application from its Trunk template.

Synchronised from reconciler/shared/ by sync-shared.sh: edit it there, not in an application's tools/shared/.
Specification: §5.2, §5.3, and §5.6 of reconciler/UNIFY.md.

tools/shared/stamp-build.sh runs it at the end of Trunk's post-build hook, from the application root, after the build
stamp has been written. It reads the staged index.html, in which Trunk has already inserted the hashed asset names,
and writes into the same staging folder:

  <slug>-<locale>.html   one complete page per interface locale, every placeholder replaced;
  index.html             the International page at the bare address (hreflang x-default): the same tool with its
                         interface in British English, for texts in any language (UNIFY §5.2). Each application
                         decides what "any language" means: ШиК offers only its international rules there, the
                         reflower works without a dictionary, Ёпрст keeps its rules, all of them Russian.

Inputs, all UTF-8 JSON:
  web/i18n/site.json            {"slug", "base" (absolute address ending in /), "locales", "default", "repository"}
  web/i18n/<locale>.json        the application's catalogue: the keys common to the triad (pane labels, footer, locale
                                names), kept identical in the three applications, followed by its own keys
  web/i18n/int.json (optional)  overrides of the English catalogue for the International page (its locale name)

Catalogues are flat objects, one key per line; a key may not occur twice. A value is a string, or, for runtime
messages only, an object of plural forms ("one", "few", "many", "other") chosen by Intl.PluralRules in shared/i18n.js.
Keys beginning with "msg." are runtime messages: they are embedded, without the prefix, as
<script type="application/json" id="messages">.

Placeholders in the template:
  {{key}}        the catalogue string, HTML-escaped (valid in element content and in attribute values); in the about
                 paragraphs (about.*) «GitHub» and the other two applications' names also become links
  {{@locale}}    the page's locale code, "int" for the International page (for <html data-locale>)
  {{@lang}}      the language of the interface (for <html lang>): the locale code, "en" for the International page
  {{@head}}      content-language, canonical, the five hreflang alternates (four locales and x-default), Open Graph,
                 and the JSON-LD description of the application (UNIFY §5.5); the template keeps <title>, the
                 description; the favicon is the main site's /favicon.ico, which browsers fetch unasked
  {{@locales}}   the language links with flags and names; the current page's link has aria-current
  {{@triad}}     the logos of the three applications, each linking to its page in the same language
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

# The International page: its locale code, the catalogue its interface is taken from (British English, by the owner's
# decision), and its flag, a globe on a sky-blue field, which stands for no country.
INTERNATIONAL = "int"
INTERNATIONAL_LANGUAGE = "en"
FLAGS[INTERNATIONAL] = (
    '<svg class="flag" viewBox="0 0 30 20" aria-hidden="true"><path fill="#4b92db" d="M0 0h30v20H0z"/>'
    '<g fill="none" stroke="#fff" stroke-width="1.2"><circle cx="15" cy="10" r="7"/>'
    '<ellipse cx="15" cy="10" rx="3" ry="7"/><path d="M8 10h14M9.1 6.3h11.8M9.1 13.7h11.8M15 3v14"/></g></svg>')

# Open Graph (UNIFY §5.5). og:locale needs a territory; the International page, English in interface, is en_GB. The
# site name is the main site's title, the same in every locale. og:image waits for the owner's preview image.
OG_LOCALES = {"ru": "ru_RU", "uk": "uk_UA", "en": "en_GB", "fr": "fr_FR", INTERNATIONAL: "en_GB"}
OG_SITE_NAME = "Andreï V. Kostyrka’s web site"
# The licence page that the footers link to, named in the JSON-LD as well.
LICENCE_URL = "https://interoperable-europe.ec.europa.eu/collection/eupl"
# The triad in its processing order: each application's slug (also its folder, beside the other two under /tools/),
# its logo (in shared/, copied into every application), and the common catalogue key of its name.
TRIAD = [("reflower", "rafflesia-flower-ustrazhoper.png", "triad.reflower"),
         ("schik", "schik-paragraph-exclamation-guillemet.png", "triad.schik"),
         ("yoprst", "hedgehog-with-a-toilet-brush.png", "triad.yoprst")]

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
    site = {**site, "version": cargo_version()}
    # The International page overwrites the template last: every page is rendered from the template read above.
    for locale in [*site["locales"], INTERNATIONAL]:
        page = render_page(template, site, catalogues, locale, analytics)
        (staging / page_name(site, locale)).write_text(page, "utf-8")

    written = ", ".join(page_name(site, locale) for locale in site["locales"])
    print(f"localise: wrote {written} and the International index.html; analytics {'on' if analytics else 'off'}")


def cargo_version():
    """The package version, read as stamp-build.sh reads it: the first `version = "…"` line of Cargo.toml."""
    match = re.search(r'^version\s*=\s*"([^"]*)"', Path("Cargo.toml").read_text("utf-8"), re.MULTILINE)
    if match is None:
        raise BuildError("Cargo.toml has no version line")
    return match[1]


def page_name(site, locale):
    """The file of a page; the International page is the folder's index.html."""
    return "index.html" if locale == INTERNATIONAL else f"{site['slug']}-{locale}.html"


def page_url(site, locale):
    """The absolute address of a page; the International page has the bare folder address, not …/index.html."""
    return site["base"] if locale == INTERNATIONAL else site["base"] + page_name(site, locale)


def page_href(site, locale):
    """The relative link to a page from its neighbours in the same folder."""
    return "./" if locale == INTERNATIONAL else page_name(site, locale)


# ── Catalogues ───────────────────────────────────────────────────────────────────────────────────────────────────

def load_catalogues(site):
    """Read the catalogue of each locale; fill gaps from the default locale."""
    tables = {}
    for locale in site["locales"]:
        path = Path("web/i18n") / f"{locale}.json"
        table = read_catalogue(path) if path.exists() else {}
        for key, value in table.items():
            check_value(path, key, value)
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

    # The International page: the English catalogue with the few overrides of int.json.
    if INTERNATIONAL_LANGUAGE not in tables:
        raise BuildError(f"the International page needs the locale {INTERNATIONAL_LANGUAGE} in web/i18n/site.json")
    international = dict(tables[INTERNATIONAL_LANGUAGE])
    path = Path("web/i18n") / f"{INTERNATIONAL}.json"
    overrides = read_catalogue(path) if path.exists() else {}
    for key, value in overrides.items():
        if key not in default:
            raise BuildError(f"{path}: {key} overrides no key of the default locale {site['default']}")
        check_value(path, key, value)
        international[key] = value
    tables[INTERNATIONAL] = international
    return tables


def read_catalogue(path):
    """A catalogue as a dictionary; a key written twice fails the build rather than silently keeping the later value
    (the common keys and the application's own share one file)."""
    def reject_repeated_keys(pairs):
        table = {}
        for key, value in pairs:
            if key in table:
                raise BuildError(f"{path}: key {key} occurs twice")
            table[key] = value
        return table
    return json.loads(path.read_text("utf-8"), object_pairs_hook=reject_repeated_keys)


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
    language = INTERNATIONAL_LANGUAGE if locale == INTERNATIONAL else locale
    specials = {
        "@locale": locale,
        "@lang": language,
        "@head": "\n  ".join([f'<meta http-equiv="content-language" content="{language}">',
                              f'<link rel="canonical" href="{page_url(site, locale)}">', *alternates(site),
                              *open_graph(site, table, locale), structured_data(site, catalogues, locale)]),
        "@locales": language_links(site, catalogues, locale),
        "@triad": triad_links(site, table, locale),
        "@messages": runtime_messages(table),
        "@analytics": ANALYTICS if analytics else "",
    }

    def replace(match):
        key = match[1]
        if key in specials:
            return specials[key]
        if key not in table or not isinstance(table[key], str):
            raise BuildError(f"index.html: placeholder {{{{{key}}}}} has no string in the {locale} catalogue")
        if key.startswith("about."):
            return about_links(html.escape(table[key]), site, table, locale)
        return html.escape(table[key])

    page = PLACEHOLDER.sub(replace, template)
    if "{{" in page:
        raise BuildError(f"{page_name(site, locale)}: a malformed placeholder remains near "
                         f"{page[page.index('{{'):][:40]!r}")
    return page


def alternates(site):
    """The same five hreflang lines on every page: Google and Yandex require the full set. The International page is
    the x-default, the page for visitors whose language has none of its own."""
    lines = [f'<link rel="alternate" hreflang="{locale}" href="{page_url(site, locale)}">'
             for locale in site["locales"]]
    lines.append(f'<link rel="alternate" hreflang="x-default" href="{page_url(site, INTERNATIONAL)}">')
    return lines


def open_graph(site, table, locale):
    """Link previews: the page's own title, description, and address, and its locale with the other three."""
    own = OG_LOCALES[locale]
    others = [OG_LOCALES[other] for other in site["locales"] if OG_LOCALES[other] != own]
    properties = [("og:type", "website"), ("og:site_name", OG_SITE_NAME), ("og:title", table["title"]),
                  ("og:description", table["description"]), ("og:url", page_url(site, locale)), ("og:locale", own),
                  *(("og:locale:alternate", other) for other in others)]
    return [f'<meta property="{name}" content="{html.escape(value)}">' for name, value in properties]


def structured_data(site, catalogues, locale):
    """The schema.org WebApplication of the page, as JSON-LD: the application in the page's language, its names in the
    other locales, the authors in Latin script with their Cyrillic names (`footer.author`, and `footer.coauthor` if
    the application has one), free of charge, under the EUPL. Parsed back before it is written."""
    table = catalogues[locale]
    names = []
    for other in [*site["locales"], INTERNATIONAL]:
        name = catalogues[other]["app.name"]
        if name != table["app.name"] and name not in names:
            names.append(name)
    authors = []
    for key in ("footer.author", "footer.coauthor"):
        if key in table:
            authors.append({"@type": "Person", "name": catalogues[INTERNATIONAL_LANGUAGE][key],
                            "alternateName": catalogues["ru"][key] if "ru" in catalogues else table[key]})
    data = {
        "@context": "https://schema.org",
        "@type": "WebApplication",
        "name": table["app.name"],
        "alternateName": names,
        "description": table["description"],
        "url": page_url(site, locale),
        "inLanguage": INTERNATIONAL_LANGUAGE if locale == INTERNATIONAL else locale,
        "applicationCategory": "UtilitiesApplication",
        "operatingSystem": "Any",
        "browserRequirements": "Requires JavaScript and WebAssembly.",
        "isAccessibleForFree": True,
        "offers": {"@type": "Offer", "price": "0", "priceCurrency": "EUR"},
        "author": authors,
        "license": LICENCE_URL,
        "softwareVersion": site["version"],
    }
    text = json.dumps(data, ensure_ascii=False, separators=(",", ":"))
    if json.loads(text) != data:
        raise BuildError(f"{page_name(site, locale)}: the JSON-LD does not parse back")
    # "</" is escaped so that no value can close the script element early.
    return '<script type="application/ld+json">' + text.replace("</", "<\\/") + "</script>"


def language_links(site, catalogues, current):
    """Ordinary links, which crawlers follow; shared/i18n.js stores data-locale in the cookie and carries the input
    over. The International link, last, has no hreflang: "int" is no language tag, and its text is English."""
    links = []
    for locale in [*site["locales"], INTERNATIONAL]:
        if locale not in FLAGS:
            raise BuildError(f"no flag is drawn for the locale {locale}")
        marker = ' aria-current="page"' if locale == current else ""
        name = html.escape(catalogues[locale]["locale.name"])
        if locale == INTERNATIONAL:
            language = f'lang="{INTERNATIONAL_LANGUAGE}"'
        else:
            language = f'hreflang="{locale}" lang="{locale}"'
        links.append(f'<a href="{page_href(site, locale)}" data-locale="{locale}" {language}{marker}>'
                     f'{FLAGS[locale]} {name}</a>')
    label = html.escape(catalogues[current]["locales.label"])
    return f'<nav class="locales" aria-label="{label}">' + "".join(links) + "</nav>"


def triad_links(site, table, locale):
    """The three logos, each a link to that application's page in the language of this one; the current application's
    link has aria-current, and the stylesheet fades the other two. The applications are sibling folders, so a link to
    another goes up one level: ../schik/schik-fr.html, or ../schik/ from the International page."""
    if site["slug"] not in [slug for slug, _, _ in TRIAD]:
        raise BuildError(f"web/i18n/site.json: the slug {site['slug']} is not one of the triad")
    links = []
    for slug, image, key in TRIAD:
        if not isinstance(table.get(key), str):
            raise BuildError(f"the {locale} catalogue has no string {key} for the triad logos")
        name = html.escape(table[key])
        if slug == site["slug"]:
            href, marker = page_href(site, locale), ' aria-current="page"'
        else:
            href, marker = sibling_href(slug, locale), ""
        links.append(f'<a href="{href}" title="{name}"{marker}>'
                     f'<img src="shared/{image}" alt="{name}" width="128" height="128"></a>')
    return '<div class="triad">' + "".join(links) + "</div>"


def sibling_href(slug, locale):
    """The relative link to another application's page in the same language: the applications are sibling folders,
    so ../schik/schik-fr.html, or the bare ../schik/ for the International page."""
    return f"../{slug}/" + ("" if locale == INTERNATIONAL else page_name({"slug": slug}, locale))


def about_links(text, site, table, locale):
    """Links written into an about paragraph, which the catalogue keeps as plain text: «GitHub» leads to this
    application's repository (site.json), and the name of each other application of the triad, in whatever inflection
    («Устражёпером», «Ёпрстом»: the name and any letters after it), to its page in the same language. The text is
    already escaped, so the inserted links are the only markup in it."""
    if "repository" not in site:
        raise BuildError("web/i18n/site.json: no repository for the GitHub link of the about section")
    text = re.sub(r"(?<!\w)GitHub(?!\w)", f'<a href="{html.escape(site["repository"])}">GitHub</a>', text)
    for slug, _, key in TRIAD:
        if slug == site["slug"]:
            continue
        name = re.escape(html.escape(table[key]))
        link = f'<a href="{sibling_href(slug, locale)}">'
        text = re.sub(rf"(?<!\w){name}\w*", lambda found: link + found[0] + "</a>", text)
    return text


def runtime_messages(table):
    messages = {key[len("msg."):]: value for key, value in table.items() if key.startswith("msg.")}
    # "</" is escaped so that no message can close the script element early.
    text = json.dumps(messages, ensure_ascii=False, separators=(",", ":")).replace("</", "<\\/")
    return f'<script type="application/json" id="messages">{text}</script>'


if __name__ == "__main__":
    try:
        main()
    except BuildError as error:
        sys.exit(f"localise: {error}")
