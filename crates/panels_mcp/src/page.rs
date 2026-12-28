//! The scripts the browser tools run in the page. Agent-provided strings reach them only as JSON.

use serde_json::{Value, json};

const HELPERS: &str = r#"
const INTERACTIVE = 'a[href], button, input:not([type="hidden"]), textarea, select, [role="button"], [role="link"], [contenteditable]:not([contenteditable="false"])';
const visible = (el) => {
  const rect = el.getBoundingClientRect();
  const style = getComputedStyle(el);
  return rect.width > 0 && rect.height > 0 && style.display !== 'none' && style.visibility !== 'hidden';
};
const clip = (text, max) => Array.from(text.slice(0, max * 2)).slice(0, max).join('');
const BUTTON_INPUTS = ['button', 'submit', 'reset'];
const labelOf = (el) => {
  const field = el.matches('input, textarea, select');
  const candidates = [
    el.getAttribute('aria-label'),
    field ? el.labels?.[0]?.innerText : el.innerText,
    el.matches('input') && BUTTON_INPUTS.includes(el.type) ? el.value : null,
    el.getAttribute('placeholder'),
    el.getAttribute('title'),
    el.getAttribute('alt'),
    el.querySelector('img[alt]')?.getAttribute('alt'),
    el.getAttribute('name'),
  ];
  const found = candidates.find((text) => text && text.trim());
  return found ? found.replace(/\s+/g, ' ').trim() : '';
};
const kindOf = (el) => {
  const role = el.getAttribute('role');
  if (el.matches('a[href]') || role === 'link') return 'link';
  if (el.matches('button') || role === 'button') return 'button';
  if (el.matches('input')) return 'input ' + el.type;
  if (el.matches('textarea, select')) return el.tagName.toLowerCase();
  return 'editable';
};
"#;

const READ: &str = r#"
document.querySelectorAll('[data-lt-ref]').forEach((el) => el.removeAttribute('data-lt-ref'));
const elements = Array.from(document.querySelectorAll(INTERACTIVE))
  .filter(visible)
  .slice(0, 100)
  .map((el, index) => {
    el.setAttribute('data-lt-ref', String(index + 1));
    return { ref: index + 1, kind: kindOf(el), label: clip(labelOf(el), 100) };
  });
const body = document.body ? document.body.innerText : '';
const head = Array.from(body.slice(0, 40002));
return {
  title: document.title,
  url: location.href,
  text: head.slice(0, 20000).join(''),
  truncated: head.length > 20000,
  elements,
};
"#;

const FIND: &str = r#"
if (arg.ref !== null) {
  const el = document.querySelector('[data-lt-ref="' + Number(arg.ref) + '"]');
  if (!el) return { error: 'No element has ref ' + arg.ref + '. Call browser_read again and use a ref from its answer.' };
  return { el };
}
if (arg.selector !== null) {
  let el;
  try { el = document.querySelector(arg.selector); }
  catch (error) { return { error: 'Invalid CSS selector. Fix it, or use a ref from browser_read.' }; }
  if (!el) return { error: 'No element matches the selector. Call browser_read and use a ref.' };
  return { el };
}
const want = arg.text.replace(/\s+/g, ' ').trim().toLowerCase();
const textOf = (el) => (labelOf(el) || el.innerText || '').replace(/\s+/g, ' ').trim();
const exact = (el) => textOf(el).toLowerCase() === want;
const contains = (el) => textOf(el).toLowerCase().includes(want);
const interactive = Array.from(document.querySelectorAll(INTERACTIVE)).filter(visible);
const others = () => Array.from(document.querySelectorAll('body *')).filter(
  (el) => !el.matches('script, style') && visible(el),
);
const innermost = (found) => found.filter((el) => !found.some((other) => other !== el && el.contains(other)));
let found = [];
for (const search of [
  () => interactive.filter(exact),
  () => interactive.filter(contains),
  () => innermost(others().filter(exact)),
  () => innermost(others().filter(contains)),
]) {
  found = search();
  if (found.length > 0) break;
}
if (found.length === 0) return { error: 'No visible element has that text. Call browser_read to see what is on the page.' };
if (found.length > 1) {
  const names = found.slice(0, 5).map((el) => {
    const ref = el.getAttribute('data-lt-ref');
    return '"' + clip(textOf(el), 80) + '"' + (ref ? ' (ref ' + ref + ')' : '');
  });
  return { error: found.length + ' elements match: ' + names.join(', ') + '. Call browser_read and click by ref.' };
}
return { el: found[0] };
"#;

const LOCATE: &str = r#"
const target = find(arg);
if (target.error) return target;
target.el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
const rect = target.el.getBoundingClientRect();
if (rect.width === 0 || rect.height === 0) return { error: 'The element is not visible. Call browser_read and pick another.' };
return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
"#;

const FOCUS: &str = r#"
let el;
if (arg.ref !== null || arg.selector !== null) {
  const target = find(arg);
  if (target.error) return target;
  el = target.el;
  el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
  el.focus();
  if (document.activeElement !== el && !el.contains(document.activeElement)) {
    return { error: 'That element cannot take focus. Call browser_read and pick a text field.' };
  }
  el = document.activeElement;
} else {
  el = document.activeElement;
  if (!el || el === document.body || el === document.documentElement) {
    return { error: 'No element is focused. Pass the ref or selector of a text field.' };
  }
}
const textInput = el.matches('input') && !['button', 'checkbox', 'color', 'file', 'image', 'radio', 'range', 'reset', 'submit'].includes(el.type);
const field = textInput || el.matches('textarea');
if (field && (el.disabled || el.readOnly)) return { error: 'That field is disabled or read only.' };
if (!field && !el.isContentEditable && !el.matches('iframe') && !el.shadowRoot) {
  return { error: 'That element does not accept text. Call browser_read and pick a text field.' };
}
if (arg.clear) {
  if (field) {
    el.select();
  } else {
    const range = document.createRange();
    range.selectNodeContents(el);
    const selection = getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
  }
}
return {};
"#;

pub(crate) const READY_STATE: &str = "({ ready: document.readyState, url: location.href })";
pub(crate) const TITLE_AND_URL: &str = "({ title: document.title, url: location.href })";

pub(crate) fn read_script() -> String {
    format!("(() => {{{HELPERS}{READ}}})()")
}

/// Which element a tool call means.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Locator<'a> {
    pub reference: Option<u32>,
    pub text: Option<&'a str>,
    pub selector: Option<&'a str>,
}

impl Locator<'_> {
    fn to_json(self) -> Value {
        json!({ "ref": self.reference, "text": self.text, "selector": self.selector })
    }
}

fn element_script(body: &str, arg: &Value) -> String {
    format!("((arg) => {{{HELPERS}const find = (arg) => {{{FIND}}};\n{body}}})({arg})")
}

/// Scrolls the element into view and answers its center as `{x, y}`, or `{error}`.
pub(crate) fn locate_script(locator: Locator) -> String {
    element_script(LOCATE, &locator.to_json())
}

/// Focuses the field to type into, selecting its content if `clear`, and answers `{}` or
/// `{error}`.
pub(crate) fn focus_script(locator: Locator, clear: bool) -> String {
    let mut arg = locator.to_json();
    arg["clear"] = json!(clear);
    element_script(FOCUS, &arg)
}
