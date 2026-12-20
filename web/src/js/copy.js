// The Copy buttons: a <button data-copy> copies the text of the <code> in the same .copy element. It listens on
// the document, so a button a <template> copies in later works too.
//
// The clipboard API needs a secure context, which plain HTTP on a LAN is not, so there the button selects the
// text instead, and copies it too where the browser still allows that.

function said(button, word) {
  const label = button.dataset.label ?? (button.dataset.label = button.textContent);
  button.textContent = word;
  setTimeout(() => (button.textContent = label), 2000);
}

function select(code) {
  const range = document.createRange();
  range.selectNodeContents(code);
  const selection = window.getSelection();
  selection.removeAllRanges();
  selection.addRange(range);
  let copied = false;
  try {
    copied = document.execCommand("copy");
  } catch (e) {
    copied = false;
  }
  return copied ? "Copied" : "Selected";
}

// A caller may reveal the full value before selecting it on browsers without clipboard access.
export async function copyCode(code, reveal = () => {}) {
  if (window.isSecureContext && navigator.clipboard) {
    try {
      await navigator.clipboard.writeText(code.textContent);
      return "Copied";
    } catch (e) {
      // Fall back to selecting the value.
    }
  }
  reveal();
  return select(code);
}

document.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-copy]");
  const code = button && button.closest(".copy")?.querySelector("code");
  if (!code) return;
  copyCode(code).then((result) => said(button, result));
});
