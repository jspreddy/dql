// The cache key unlock form. dqlrs keeps its workspace caches encrypted with a key that is
// stored only behind a password. `dqlrs web` asks for it here, not at the terminal.
//
// GET /api/cache-key says "unlocked", "locked" (a password exists), "new" (choose one),
// "upgrade" (wrap an older readable key with a new password), or "off". POST /api/cache-key
// with { password, new } unlocks or creates; `new` says the page asked for a new password. If
// another dqlrs process set one first, the reply is 409 with state "locked", and the form switches
// to asking for that password. The header pill reopens the form after "Not now". Its label
// follows the state: a lock, a first password, or wrapping an older key. In every case it
// says the workspace caches stay off.

const MIN_PASSWORD = 8;

const COPY = {
  locked: {
    title: "Unlock the cache",
    text: "dqlrs keeps its workspace caches encrypted. Enter the cache password to use them in this session.",
    ok: "Unlock",
  },
  new: {
    title: "Choose a cache password",
    text: "dqlrs encrypts its workspace caches with a key kept behind this password. If you forget it, the caches can't be read and fill again as you work.",
    ok: "Save password",
  },
  upgrade: {
    title: "Protect the cache with a password",
    text: "dqlrs now keeps its cache key behind a password. Choose one to keep using the caches you have. Until it is saved, they can't be read.",
    ok: "Save password",
  },
};

function element(tag, props = {}, children = []) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (key === "class") el.className = value;
    else if (key === "hidden") el.hidden = value;
    else el.setAttribute(key, value);
  }
  el.append(...children);
  return el;
}

// The header button for each state that still needs a password. `tone` is "locked" only
// when a password already exists; choosing or upgrading one is setup, not an error.
export function cacheStatus(state) {
  if (state === "locked") {
    return {
      label: "Cache locked, caches off",
      detail: "Workspace caches stay off until you unlock.",
      tone: "locked",
    };
  }
  if (state === "new") {
    return {
      label: "Set a password, caches off",
      detail: "Workspace caches stay off until you set a password.",
      tone: "setup",
    };
  }
  if (state === "upgrade") {
    return {
      label: "Protect the cache, caches off",
      detail: "Workspace caches stay off until you protect them.",
      tone: "setup",
    };
  }
  return null;
}

// Autofill and the length rules for the password pair. A new password and the
// "type it again" field share `new-password`, so a password manager treats them
// as one password. The length is shown before submit. The server refuses a
// password longer than 1024 bytes (`key_wrap::check_passphrase`).
export function passwordFieldHelp(state) {
  if (state === "locked") {
    return { password: "current-password", confirm: "off", hint: "" };
  }
  if (state === "new" || state === "upgrade") {
    return {
      password: "new-password",
      confirm: "new-password",
      hint: "At least 8 characters, and at most 1024 bytes.",
    };
  }
  return null;
}

// The server's errors are lowercase clauses ("that password didn't unlock the cache").
function sentence(message) {
  const text = String(message || "").trim();
  if (!text) return "";
  const capital = text[0].toUpperCase() + text.slice(1);
  return /[.!?]$/.test(capital) ? capital : `${capital}.`;
}

// What the form says when POST /api/cache-key fails.
// A reply that names the problem is shown as a sentence. Unlocking, saving a new
// password, and a request that never got a reply each get their own line.
export function cacheSubmitError(failure, state) {
  const raw = String(failure?.message ?? "").trim();
  const answered = Number.isInteger(failure?.status) && failure.status > 0;
  if (!answered || failure?.serverAway) {
    return "The cache password could not be checked. Try again.";
  }
  if (!raw || raw.toLowerCase() === "request failed") {
    if (state === "new" || state === "upgrade") return "That password could not be saved.";
    return "That password didn't unlock the cache.";
  }
  return sentence(raw);
}

function field(id, label) {
  const input = element("input", {
    id,
    type: "password",
    class: "cache-key-input",
    autocomplete: "off",
    spellcheck: "false",
  });
  return { input, row: element("label", { class: "cache-key-field", for: id }, [label, input]) };
}

/**
 * `startCacheKey({ api, pill, onUnlocked })` checks the key once. `api(url, options)` is the
 * page's fetch helper. Returns `{ unlocked(), open(), ready }`. `unlocked()` drops the form.
 * `ready` settles when the status is known. `open()` shows the form after the file tree loads.
 */
export function startCacheKey({ api, pill, onUnlocked = () => {}, parent = document.body }) {
  const title = element("h2", { id: "cache-key-title", class: "dialog-title" });
  const text = element("p", { id: "cache-key-text", class: "cache-key-text" });
  const password = field("cache-key-password", "Password");
  const confirm = field("cache-key-confirm", "Type it again");
  const reveal = element("button", { type: "button", id: "cache-key-reveal", class: "btn cache-key-reveal" }, ["Show password"]);
  const hint = element("p", { id: "cache-key-hint", class: "cache-key-hint", hidden: true });
  const error = element("p", { id: "cache-key-error", class: "cache-key-error", role: "alert", hidden: true });
  const later = element("button", { type: "button", id: "cache-key-later", class: "btn" }, ["Not now"]);
  const ok = element("button", { type: "submit", id: "cache-key-ok", class: "btn btn-primary" }, ["Unlock"]);
  const form = element("form", { class: "dialog-card cache-key-card", id: "cache-key-form" }, [
    title,
    text,
    password.row,
    reveal,
    confirm.row,
    hint,
    error,
    element("div", { class: "dialog-actions" }, [later, ok]),
  ]);
  const dialog = element(
    "dialog",
    { id: "cache-key-pop", class: "dialog", "aria-labelledby": "cache-key-title", "aria-describedby": "cache-key-text" },
    [form],
  );
  parent.append(dialog);
  let state = "unlocked";

  function showError(message) {
    error.textContent = message;
    error.hidden = !message;
  }

  function paint(next) {
    state = next;
    const asks = Object.hasOwn(COPY, state);
    pill.hidden = !asks;
    if (!asks) {
      if (dialog.open) dialog.close();
      return;
    }
    const copy = COPY[state];
    const status = cacheStatus(state);
    pill.textContent = status.label;
    pill.dataset.state = status.tone === "locked" ? "locked" : "setup";
    pill.title = status.detail;
    title.textContent = copy.title;
    text.textContent = copy.text;
    ok.textContent = copy.ok;
    confirm.row.hidden = state === "locked";
    const help = passwordFieldHelp(state);
    password.input.autocomplete = help.password;
    confirm.input.autocomplete = help.confirm;
    hint.textContent = help.hint;
    hint.hidden = !help.hint;
  }

  function hidePassword() {
    password.input.type = "password";
    confirm.input.type = "password";
    reveal.textContent = "Show password";
  }

  function open() {
    if (!Object.hasOwn(COPY, state)) return;
    password.input.value = "";
    confirm.input.value = "";
    hidePassword();
    showError("");
    if (!dialog.open) dialog.showModal();
    password.input.focus();
  }

  function unlocked() {
    paint("unlocked");
  }

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const value = password.input.value;
    if (state !== "locked") {
      if ([...value].length < MIN_PASSWORD) {
        showError(`Use at least ${MIN_PASSWORD} characters.`);
        password.input.focus();
        return;
      }
      if (value !== confirm.input.value) {
        showError("The two passwords don't match.");
        confirm.input.focus();
        return;
      }
    }
    ok.disabled = true;
    showError("");
    try {
      const reply = await api("/api/cache-key", {
        method: "POST",
        body: { password: value, new: state !== "locked" },
      });
      password.input.value = "";
      confirm.input.value = "";
      paint(reply.state || "unlocked");
      onUnlocked();
    } catch (failure) {
      // Another dqlrs process chose a password first: switch to asking for that one.
      // The message stays about the attempt that failed, even if the form then changes.
      const tried = state;
      const next = failure?.payload?.state;
      if (next && next !== state && Object.hasOwn(COPY, next)) {
        paint(next);
        password.input.value = "";
        confirm.input.value = "";
      }
      showError(cacheSubmitError(failure, tried));
      password.input.select();
    } finally {
      ok.disabled = false;
    }
  });
  reveal.addEventListener("click", () => {
    const showing = password.input.type === "text";
    const type = showing ? "password" : "text";
    password.input.type = type;
    confirm.input.type = type;
    reveal.textContent = showing ? "Show password" : "Hide password";
    password.input.focus();
  });
  later.addEventListener("click", () => dialog.close());
  pill.addEventListener("click", open);

  // Escape uses the dialog's own dismiss. The form stays closed until the
  // page has finished loading the file tree, then `open` shows it.
  const ready = api("/api/cache-key")
    .then((reply) => {
      paint(reply.state || "unlocked");
    })
    .catch(() => paint("unlocked"));

  return { unlocked, open, ready };
}
