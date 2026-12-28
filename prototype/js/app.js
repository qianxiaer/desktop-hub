function qs(sel, root) { return (root || document).querySelector(sel); }
function qsa(sel, root) { return Array.from((root || document).querySelectorAll(sel)); }

function setDrawerVisible(visible) {
  const drawer = qs("#drawer");
  const btn = qs("#toggleDrawerBtn");
  if (!drawer || !btn) return;
  drawer.classList.toggle("hidden", !visible);
  btn.textContent = visible ? "🧹 桌面整理" : "📥 展开整理";
}

function applyEnterHomeRule() {
  const count = Number(document.body.dataset.inboxCount || "0");
  setDrawerVisible(count > 0);
}

function getDragAfterElement(container, selector, x, y, axis) {
  const items = qsa(selector, container).filter((el) => !el.classList.contains("placeholder") && el.dataset.fixed !== "all");
  return items.find((el) => {
    const box = el.getBoundingClientRect();
    if (axis === "x") {
      return x < box.left + box.width / 2;
    }
    if (y < box.top - 8) return true;
    return y <= box.bottom + 8 && x < box.left + box.width / 2;
  }) || null;
}

function autoScrollContainer(container, event, axis) {
  const box = container.getBoundingClientRect();
  const edge = 40;
  if (axis === "x") {
    if (event.clientX < box.left + edge) container.scrollLeft -= 18;
    else if (event.clientX > box.right - edge) container.scrollLeft += 18;
    return;
  }
  if (event.clientY < box.top + edge) container.scrollTop -= 18;
  else if (event.clientY > box.bottom - edge) container.scrollTop += 18;
}

function setupReorder(container, itemSelector, axis, savedTip) {
  if (!container) return;
  let dragged = null;
  const slot = document.createElement("div");
  slot.className = "drop-slot " + (axis === "x" ? "drop-slot-tab" : "drop-slot-card");

  qsa(itemSelector, container).forEach((el) => {
    if (el.dataset.fixed === "all") return;
    el.draggable = true;
    el.addEventListener("dragstart", (event) => {
      dragged = el;
      const ghost = el.cloneNode(true);
      ghost.style.position = "absolute";
      ghost.style.top = "-9999px";
      ghost.style.opacity = "0.9";
      document.body.appendChild(ghost);
      event.dataTransfer.setDragImage(ghost, event.offsetX || 20, event.offsetY || 20);
      event.dataTransfer.effectAllowed = "move";
      setTimeout(() => ghost.remove(), 0);
      el.classList.add("placeholder");
    });
    el.addEventListener("dragend", () => {
      if (slot.parentNode) {
        slot.parentNode.insertBefore(dragged, slot);
        slot.remove();
      }
      dragged.classList.remove("placeholder");
      dragged = null;
      if (qs("#statusTip") && savedTip) qs("#statusTip").textContent = savedTip;
    });
  });
  container.addEventListener("dragover", (event) => {
    event.preventDefault();
    if (!dragged) return;
    autoScrollContainer(container, event, axis);
    if (slot.parentNode) slot.remove();
    const after = getDragAfterElement(container, itemSelector, event.clientX, event.clientY, axis);
    const next = dragged.nextElementSibling;
    if (after === next || (!after && !next)) return;
    if (!after) container.appendChild(slot);
    else container.insertBefore(slot, after);
  });
}

function isAllTabActive() {
  const active = qs("#catTabs .tab.active");
  return !active || active.dataset.fixed === "all";
}

function sortCardsByFrequency() {
  const container = qs(".cards");
  if (!container) return;
  const cards = qsa(".card", container);
  cards.sort((a, b) => Number(b.dataset.count || 0) - Number(a.dataset.count || 0));
  cards.forEach((el) => container.appendChild(el));
}

function setCardDragEnabled(enabled) {
  const container = qs(".cards");
  if (container) container.classList.toggle("freq-sort", !enabled);
  qsa(".card").forEach((el) => {
    el.draggable = !!enabled;
  });
}

function applyWorkspaceSortMode() {
  const onAll = isAllTabActive();
  setCardDragEnabled(!onAll);
  if (onAll) sortCardsByFrequency();
}

function bumpCardCount(name) {
  const card = qsa(".card").find((el) => el.dataset.name === name);
  if (!card) return;
  card.dataset.count = String(Number(card.dataset.count || 0) + 1);
  if (isAllTabActive()) sortCardsByFrequency();
}

function setupCategoryScroll() {
  const tabs = qs("#catTabs");
  const left = qs("#catScrollLeft");
  const right = qs("#catScrollRight");
  if (!tabs || !left || !right) return;

  function update() {
    const overflow = tabs.scrollWidth > tabs.clientWidth + 1;
    left.classList.toggle("show", overflow);
    right.classList.toggle("show", overflow);
    left.disabled = tabs.scrollLeft <= 0;
    right.disabled = tabs.scrollLeft + tabs.clientWidth >= tabs.scrollWidth - 1;
  }

  left.addEventListener("click", () => {
    tabs.scrollLeft -= 180;
    update();
  });
  right.addEventListener("click", () => {
    tabs.scrollLeft += 180;
    update();
  });
  tabs.addEventListener("scroll", update);
  window.addEventListener("resize", update);
  update();
}

document.addEventListener("DOMContentLoaded", () => {
  applyEnterHomeRule();
  setupCategoryScroll();
  setupReorder(qs("#catTabs"), ".tab", "x", "✅ 分类顺序已保存");
  setupReorder(qs(".cards"), ".card", "xy", "✅ 图标顺序已保存");
  applyWorkspaceSortMode();

  qsa("#catTabs .tab").forEach((tab) => {
    tab.addEventListener("click", () => {
      qsa("#catTabs .tab").forEach((item) => item.classList.remove("active"));
      tab.classList.add("active");
      applyWorkspaceSortMode();
      if (qs("#statusTip")) {
        qs("#statusTip").textContent = isAllTabActive()
          ? "✨ 全部按启动频次排序；分类页可拖拽图标。工作台卡片请双击启动。"
          : "✨ 当前分类可拖拽调整图标顺序。工作台卡片请双击启动。";
      }
    });
  });

  const toggleBtn = qs("#toggleDrawerBtn");
  if (toggleBtn) {
    toggleBtn.addEventListener("click", () => {
      const drawer = qs("#drawer");
      setDrawerVisible(drawer.classList.contains("hidden"));
    });
  }

  const createBtn = qs("#newCatBtn");
  const popover = qs("#createPopover");
  if (createBtn && popover) {
    createBtn.addEventListener("click", () => {
      popover.classList.toggle("show");
      const input = qs("#catNameInput");
      if (popover.classList.contains("show") && input) input.focus();
    });
  }

  qsa("[data-hide]").forEach((el) => {
    el.addEventListener("click", () => qs(el.dataset.hide)?.classList.remove("show"));
  });

  const createConfirm = qs("#createConfirm");
  if (createConfirm) {
    createConfirm.addEventListener("click", () => {
      const input = qs("#catNameInput");
      const tip = qs("#createError");
      if (!input.value.trim()) {
        tip?.classList.add("show");
        qs("#statusTip").textContent = "⚠️ 请输入分类名称！";
        return;
      }
      tip?.classList.remove("show");
      qs("#createPopover")?.classList.remove("show");
      qs("#statusTip").textContent = "✅ 成功新建分类: " + input.value.trim();
    });
  }

  qsa(".card").forEach((card) => {
    card.title = (card.dataset.name || "") + "\n双击打开 / 启动；右键更多操作";
    card.addEventListener("dblclick", () => {
      bumpCardCount(card.dataset.name);
      qs("#statusTip").textContent = "🚀 已启动: " + card.dataset.name;
    });
    card.addEventListener("contextmenu", (event) => {
      event.preventDefault();
      const menu = qs("#itemMenu");
      menu.style.left = event.pageX + "px";
      menu.style.top = event.pageY + "px";
      menu.classList.add("show");
      menu.dataset.target = card.dataset.name;
    });
  });

  document.addEventListener("click", () => qs("#itemMenu")?.classList.remove("show"));

  const launchAct = qs("#launchAct");
  if (launchAct) {
    launchAct.addEventListener("click", (event) => {
      event.stopPropagation();
      bumpCardCount(qs("#itemMenu").dataset.target);
      qs("#statusTip").textContent = "🚀 已启动: " + qs("#itemMenu").dataset.target;
      qs("#itemMenu")?.classList.remove("show");
    });
  }

  const trashAct = qs("#trashAct");
  if (trashAct) {
    trashAct.addEventListener("click", () => {
      const toast = qs("#toast");
      qs("#toastLabel").textContent = "⚠️ 确定将【" + qs("#itemMenu").dataset.target + "】移入系统回收站吗？可在系统回收站随时还原。";
      toast.classList.add("show");
    });
  }

  qsa(".icon-pick").forEach((btn) => {
    btn.addEventListener("click", (event) => {
      event.stopPropagation();
      const grid = qs("#iconGrid");
      const rect = btn.getBoundingClientRect();
      grid.style.left = rect.left + "px";
      grid.style.top = rect.bottom + 4 + "px";
      grid.classList.toggle("show");
      grid.dataset.target = btn.id;
    });
  });

  qsa("#iconGrid button").forEach((btn) => {
    btn.addEventListener("click", () => {
      const target = qs("#" + qs("#iconGrid").dataset.target);
      if (target) target.textContent = btn.textContent;
      qs("#iconGrid").classList.remove("show");
    });
  });

  qsa("[data-confirm-row]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const row = btn.closest(".cat-row");
      row.querySelector(".normal-actions").style.display = "none";
      row.querySelector(".confirm-inline").classList.add("show");
    });
  });

  qsa("[data-cancel-del]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const row = btn.closest(".cat-row");
      row.querySelector(".normal-actions").style.display = "flex";
      row.querySelector(".confirm-inline").classList.remove("show");
    });
  });
});
