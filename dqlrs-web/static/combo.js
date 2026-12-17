// One dropdown for the table browser: a text box that filters its list as you type, with the list
// opening right under the box, its left edge on the box's left edge. It may be wider than the box.
//
// `createCombo({ editable })` returns a wrapper element that stands in for a <select>:
// - `value` is the chosen value. An editable combo's value is the text typed, and its list only
//   suggests; a fixed combo's value is always one of its items.
// - `setItems(items, selected)` takes `{ value, label, hint }` items.
// - `disabled`, `readOnly`, and `hidden` work as on a form control.
// - It fires bubbling `input` (editable, while typing) and `change` (a choice was made) events,
//   with the wrapper as the target, so `event.target.value` and `event.target.dataset` work.

let listSeq = 0;

// The close function of each combo whose list is open, so a redraw can close the lists of boxes
// it took out of the page. A removed box gets no blur, and its list would stay on the page.
const openCombos = new Map();

/** Close every open list whose box is no longer on the page. Returns how many it closed. */
export function closeDetachedCombos() {
  let closed = 0;
  for (const [input, close] of [...openCombos]) {
    if (input.isConnected) continue;
    close();
    closed += 1;
  }
  return closed;
}

function normalize(text) {
  return String(text || "").toLowerCase();
}

/** The items whose label, value, or hint contains `query`, case-insensitive. Pure. */
export function filterItems(items, query) {
  const wanted = normalize(query).trim();
  if (!wanted) return items.slice();
  return items.filter((item) =>
    [item.label, item.value, item.hint].some((text) => normalize(text).includes(wanted)),
  );
}

/** Where the list goes: under the box, or above it when there is no room below. Pure. */
export function placeList(box, listHeight, viewportHeight, gap = 2) {
  const below = viewportHeight - box.bottom - gap;
  const above = box.top - gap;
  const up = listHeight > below && above > below;
  return {
    left: box.left,
    top: up ? Math.max(0, box.top - gap - Math.min(listHeight, above)) : box.bottom + gap,
    minWidth: box.width,
    maxHeight: Math.max(80, Math.floor(up ? above : below)),
  };
}

export function createCombo({ editable = false, label = "", placeholder = "" } = {}) {
  const wrap = document.createElement("span");
  wrap.className = editable ? "combo combo-editable" : "combo";
  const input = document.createElement("input");
  input.type = "text";
  input.className = "combo-input";
  input.spellcheck = false;
  input.autocomplete = "off";
  input.setAttribute("role", "combobox");
  input.setAttribute("aria-autocomplete", "list");
  input.setAttribute("aria-expanded", "false");
  if (label) input.setAttribute("aria-label", label);
  if (placeholder) input.placeholder = placeholder;
  const list = document.createElement("ul");
  list.className = "combo-list";
  list.id = `combo-list-${++listSeq}`;
  list.setAttribute("role", "listbox");
  if (label) list.setAttribute("aria-label", label);
  list.hidden = true;
  input.setAttribute("aria-controls", list.id);
  wrap.append(input);

  let items = [];
  let value = "";
  let shown = [];
  let active = -1;
  let typed = false;
  // The value the last input or change event reported. Blur reports only a value that differs.
  let committed = "";

  const labelOf = (wanted) => (items.find((item) => item.value === wanted) || {}).label ?? wanted;
  const showValue = () => {
    input.value = editable ? value : labelOf(value);
    wrap.dataset.value = value;
  };

  function emit(type) {
    committed = value;
    wrap.dispatchEvent(new Event(type, { bubbles: true }));
  }

  function place() {
    const spot = placeList(input.getBoundingClientRect(), list.scrollHeight, window.innerHeight);
    list.style.left = `${spot.left}px`;
    list.style.top = `${spot.top}px`;
    list.style.minWidth = `${spot.minWidth}px`;
    list.style.maxHeight = `${spot.maxHeight}px`;
  }

  function paintList() {
    list.replaceChildren();
    shown.forEach((item, index) => {
      const node = document.createElement("li");
      node.id = `${list.id}-${index}`;
      node.className = "combo-option";
      node.setAttribute("role", "option");
      node.dataset.value = item.value;
      node.setAttribute("aria-selected", item.value === value ? "true" : "false");
      node.classList.toggle("is-active", index === active);
      const text = document.createElement("span");
      text.className = "combo-option-label";
      text.textContent = item.label;
      node.append(text);
      if (item.hint) {
        const hint = document.createElement("span");
        hint.className = "combo-option-hint";
        hint.textContent = item.hint;
        node.append(hint);
      }
      list.append(node);
    });
    if (!shown.length && !editable) {
      const empty = document.createElement("li");
      empty.className = "combo-empty";
      empty.textContent = "No match";
      list.append(empty);
    }
    if (active >= 0) input.setAttribute("aria-activedescendant", `${list.id}-${active}`);
    else input.removeAttribute("aria-activedescendant");
  }

  // While open, the list follows the box through scrolling and resizing; a box taken out of the
  // page closes it.
  function follow(event) {
    if (event?.target && list.contains(event.target)) return;
    if (!input.isConnected) close();
    else place();
  }

  function isOpen() {
    return !list.hidden;
  }

  function open(query) {
    if (input.disabled || input.readOnly) return;
    shown = filterItems(items, query);
    if (editable && !shown.length) {
      close();
      return;
    }
    const current = shown.findIndex((item) => item.value === value);
    active = query ? (shown.length ? 0 : -1) : current;
    paintList();
    if (!list.isConnected) document.body.append(list);
    if (list.hidden) {
      window.addEventListener("resize", follow);
      document.addEventListener("scroll", follow, true);
    }
    list.hidden = false;
    openCombos.set(input, close);
    input.setAttribute("aria-expanded", "true");
    place();
    list.querySelector(".is-active")?.scrollIntoView({ block: "nearest" });
  }

  function close() {
    if (!isOpen()) return;
    openCombos.delete(input);
    list.hidden = true;
    list.remove();
    window.removeEventListener("resize", follow);
    document.removeEventListener("scroll", follow, true);
    active = -1;
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
  }

  function pick(item) {
    const changed = item.value !== value;
    value = item.value;
    typed = false;
    showValue();
    close();
    if (changed) {
      if (editable) emit("input");
      emit("change");
    }
  }

  function move(step) {
    if (!isOpen()) {
      open("");
      return;
    }
    if (!shown.length) return;
    active = active < 0 ? (step > 0 ? 0 : shown.length - 1) : (active + step + shown.length) % shown.length;
    paintList();
    list.querySelector(".is-active")?.scrollIntoView({ block: "nearest" });
  }

  input.addEventListener("focus", () => {
    if (!editable) input.select();
  });
  input.addEventListener("click", () => {
    if (isOpen()) return;
    if (!editable) input.select();
    open(editable ? input.value : "");
  });
  input.addEventListener("input", (event) => {
    event.stopPropagation();
    typed = true;
    if (editable) {
      value = input.value;
      wrap.dataset.value = value;
      emit("input");
    }
    open(input.value);
  });
  input.addEventListener("change", (event) => {
    // The wrapper fires its own change; the inner box's would carry the shown text.
    event.stopPropagation();
  });
  input.addEventListener("keydown", (event) => {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      move(event.key === "ArrowDown" ? 1 : -1);
    } else if (event.key === "Enter" && isOpen() && active >= 0) {
      event.preventDefault();
      pick(shown[active]);
    } else if (event.key === "Escape" && isOpen()) {
      event.preventDefault();
      event.stopPropagation();
      close();
      if (!editable) showValue();
    } else if (event.key === "Tab" && isOpen()) {
      // A fixed combo takes the match typed into it; an editable one keeps the text typed.
      if (!editable && typed && active >= 0) pick(shown[active]);
      else close();
    }
  });
  input.addEventListener("blur", () => {
    close();
    if (!editable) showValue();
    else if (typed && value !== committed) emit("change");
    typed = false;
  });
  list.addEventListener("mousedown", (event) => {
    // Keep focus in the box, so a click on an option does not blur it first.
    event.preventDefault();
  });
  list.addEventListener("click", (event) => {
    const node = event.target.closest(".combo-option");
    if (!node) return;
    const item = shown[[...list.children].indexOf(node)];
    if (item) pick(item);
    input.focus();
  });

  Object.defineProperties(wrap, {
    value: {
      get: () => value,
      set: (next) => {
        value = next == null ? "" : String(next);
        committed = value;
        showValue();
      },
    },
    disabled: {
      get: () => input.disabled,
      set: (flag) => {
        input.disabled = Boolean(flag);
        wrap.classList.toggle("is-disabled", input.disabled);
        if (input.disabled) close();
      },
    },
    readOnly: {
      get: () => input.readOnly,
      set: (flag) => {
        input.readOnly = Boolean(flag);
        wrap.classList.toggle("is-readonly", input.readOnly);
        if (input.readOnly) close();
      },
    },
    items: { get: () => items.slice() },
    input: { get: () => input },
    listbox: { get: () => list },
  });
  wrap.setItems = (next, selected) => {
    items = (next || []).filter((item) => item && item.value != null);
    if (selected !== undefined) {
      value = selected == null ? "" : String(selected);
      committed = value;
    }
    showValue();
    if (isOpen()) open(typed ? input.value : "");
  };
  wrap.focus = () => input.focus();
  return wrap;
}
