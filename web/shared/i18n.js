// Runtime messages and language links of the triad's language pages (UNIFY §5.2–5.3).
// Synchronised from reconciler/shared/ by sync-shared.sh: edit it here, never in an application's web/shared/.
//
// tools/shared/localise.py writes each page in one locale and embeds that locale's runtime catalogue as
// <script type="application/json" id="messages">. Scripts compose their sentences with t(key, params); the page's
// static text is already translated in the HTML. Nothing is fetched, and no text leaves the browser.

let messages = null;   // the catalogue, read from the page on first use
let locale = null;     // the page's locale, from <html lang>

function catalogue() {
  if (messages === null) {
    const element = document.getElementById('messages');
    messages = element ? JSON.parse(element.textContent) : {};
    locale = document.documentElement.lang || 'ru';
  }
  return messages;
}

/** Replace the catalogue, for test pages that have no generated #messages element. */
export function setMessages(table, pageLocale = 'ru') {
  messages = table;
  locale = pageLocale;
}

/**
 * The message `key` with each `{name}` replaced by params[name]. Numbers are formatted for the locale. An object of
 * plural forms is resolved by Intl.PluralRules on params.count. An unknown key yields the key itself, so that a gap
 * shows up on the page instead of breaking the script.
 */
export function t(key, params = {}) {
  let message = catalogue()[key];
  if (message === undefined) return key;
  if (typeof message === 'object') {
    message = message[new Intl.PluralRules(locale).select(params.count ?? 0)] ?? message.other;
  }
  return message.replace(/\{(\w+)\}/g, (whole, name) => {
    if (!(name in params)) return whole;
    const value = params[name];
    return typeof value === 'number' ? new Intl.NumberFormat(locale).format(value) : String(value);
  });
}

// Keys of the session store and the cookie that carry a choice of language to the next page.
const CARRIED_INPUT = 'triad-carried-input';
const YEAR_IN_SECONDS = 365 * 24 * 60 * 60;

/**
 * Wire the language links of nav.locales. A click remembers the explicit choice (data-locale: ru, uk, en, fr, or int
 * for the International page) in the cookie `lang`, which the .htaccess of the bare address reads, for the folder
 * above the application (/tools/), so that the three tools share it; and it keeps the input text in sessionStorage,
 * inside this browser tab, so that switching language does not lose it. Only a text the reader has changed is kept:
 * each page writes its own sample into `input` (its defaultValue), and an untouched sample must give way to the next
 * page's. On load, a carried text is restored once into `input` and removed from the store. The output is not
 * carried: the new page awaits Process.
 */
export function connectLocaleLinks(input) {
  const carried = sessionStorage.getItem(CARRIED_INPUT);
  if (carried !== null) {
    sessionStorage.removeItem(CARRIED_INPUT);
    input.value = carried;   // it replaces any sample text written into the page
  }

  const folder = location.pathname.replace(/[^/]*$/, '');   // /tools/yoprst/
  const parent = folder.replace(/[^/]+\/$/, '');             // /tools/
  for (const link of document.querySelectorAll('nav.locales a[data-locale]')) {
    link.addEventListener('click', () => {
      document.cookie = `lang=${link.dataset.locale}; path=${parent}; max-age=${YEAR_IN_SECONDS}; SameSite=Lax`;
      try {
        const edited = input.value !== '' && input.value !== input.defaultValue;
        if (edited) sessionStorage.setItem(CARRIED_INPUT, input.value);
      } catch {
        // A full or disabled store loses only the carried text; the link is followed as usual.
      }
    });
  }
}
