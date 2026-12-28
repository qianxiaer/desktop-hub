const THEMES = {
  sky: { name: "天际蓝", accent: "#38bdf8", primary: "#0284c7", pressed: "#0369a1" },
  violet: { name: "幻夜紫", accent: "#a78bfa", primary: "#7c3aed", pressed: "#6d28d9" },
  emerald: { name: "极客绿", accent: "#34d399", primary: "#059669", pressed: "#047857" },
  amber: { name: "落日橙", accent: "#fbbf24", primary: "#d97706", pressed: "#b45309" },
  rose: { name: "极光粉", accent: "#fb7185", primary: "#e11d48", pressed: "#be123c" },
  slate: { name: "石墨灰", accent: "#94a3b8", primary: "#475569", pressed: "#334155" },
};

const PRESETS = {
  aurora: "linear-gradient(135deg, #081b29, #0f2b46 50%, #041525)",
  nebula: "linear-gradient(135deg, #130924, #20103c 50%, #0c0517)",
  ocean: "linear-gradient(135deg, #051329, #0a2540 50%, #030e1f)",
  charcoal: "linear-gradient(135deg, #111318, #1c202a 50%, #0e1015)",
};

const state = {
  accent: "sky",
  glass: false,
  mode: "default",
  preset: "aurora",
  imageUrl: "",
  opacity: 0.65,
};

function panelColors(glass, mode) {
  const reveal = mode === "preset" || mode === "custom";
  if (reveal && glass) {
    return { title: "rgba(15, 23, 42, 0.50)", cat: "rgba(13, 19, 34, 0.42)", card: "rgba(19, 27, 46, 0.42)" };
  }
  if (reveal) {
    return { title: "rgba(15, 23, 42, 0.70)", cat: "rgba(13, 19, 34, 0.58)", card: "rgba(19, 27, 46, 0.55)" };
  }
  if (glass) {
    return { title: "rgba(15, 23, 42, 0.85)", cat: "rgba(13, 19, 34, 0.72)", card: "rgba(19, 27, 46, 0.75)" };
  }
  return { title: "#0f172a", cat: "#0d1322", card: "#131b2e" };
}

function render() {
  const theme = THEMES[state.accent];
  const preview = document.getElementById("preview");
  const panels = panelColors(state.glass, state.mode);
  document.documentElement.style.setProperty("--sky", theme.accent);
  document.documentElement.style.setProperty("--sky-deep", theme.primary);
  document.getElementById("themeLabel").style.color = theme.accent;
  document.getElementById("bgLabel").style.color = theme.accent;
  document.querySelectorAll(".pv-mini").forEach((card, index) => {
    card.style.background = panels.card;
    card.style.borderColor = index === 0 ? theme.accent : "#1e293b";
    card.querySelector(".dot").style.background = theme.primary;
  });
  preview.style.borderColor = theme.accent;

  if (state.mode === "custom" && state.imageUrl) {
    const alpha = Math.max(0.1, Math.min(0.95, state.opacity));
    preview.style.backgroundImage = `linear-gradient(rgba(11, 15, 25, ${alpha}), rgba(11, 15, 25, ${alpha})), url("${state.imageUrl}")`;
    preview.style.backgroundSize = "cover";
    preview.style.backgroundPosition = "center";
  } else if (state.mode === "preset") {
    preview.style.backgroundImage = PRESETS[state.preset];
    preview.style.backgroundSize = "cover";
  } else {
    preview.style.backgroundImage = "none";
    preview.style.backgroundColor = "#0b0f19";
  }

  document.getElementById("presetRow").hidden = state.mode !== "preset";
  document.getElementById("customBox").hidden = state.mode !== "custom";
  document.getElementById("doneBtn").style.background = theme.primary;
  document.getElementById("doneBtn").style.borderColor = theme.accent;

  document.querySelectorAll(".accent-btn").forEach((btn) => {
    const key = btn.dataset.accent;
    const item = THEMES[key];
    btn.style.color = item.accent;
    btn.classList.toggle("active", key === state.accent);
    btn.style.borderColor = key === state.accent ? item.accent : "#1e293b";
  });
  document.querySelectorAll(".preset-btn").forEach((btn) => {
    const key = btn.dataset.preset;
    btn.style.background = PRESETS[key];
    btn.classList.toggle("active", key === state.preset);
    btn.style.borderColor = key === state.preset ? theme.accent : "#334155";
  });

  const modeName = { default: "默认黑曜石", preset: "质感渐变色", custom: "自定义壁纸图片" }[state.mode];
  document.getElementById("statusTip").textContent = `当前：${theme.name} / ${modeName}`;
}

document.getElementById("accentGrid").addEventListener("click", (event) => {
  const btn = event.target.closest(".accent-btn");
  if (!btn) return;
  state.accent = btn.dataset.accent;
  render();
});

document.getElementById("glassCheck").addEventListener("change", (event) => {
  state.glass = event.target.checked;
  render();
});

document.querySelectorAll('input[name="bgMode"]').forEach((input) => {
  input.addEventListener("change", () => {
    if (!input.checked) return;
    state.mode = input.value;
    render();
  });
});

document.getElementById("presetRow").addEventListener("click", (event) => {
  const btn = event.target.closest(".preset-btn");
  if (!btn) return;
  state.preset = btn.dataset.preset;
  render();
});

document.getElementById("wallpaperInput").addEventListener("change", (event) => {
  const file = event.target.files && event.target.files[0];
  if (!file) return;
  if (state.imageUrl) URL.revokeObjectURL(state.imageUrl);
  state.imageUrl = URL.createObjectURL(file);
  document.getElementById("fileName").textContent = file.name;
  render();
});

document.getElementById("opacitySlider").addEventListener("input", (event) => {
  state.opacity = Number(event.target.value) / 100;
  document.getElementById("sliderLabel").textContent = `壁纸遮罩暗度: ${event.target.value}% (保护前景文字高对比清晰度)`;
  render();
});

document.getElementById("resetBtn").addEventListener("click", () => {
  if (state.imageUrl) URL.revokeObjectURL(state.imageUrl);
  state.accent = "sky";
  state.glass = false;
  state.mode = "default";
  state.preset = "aurora";
  state.imageUrl = "";
  state.opacity = 0.65;
  document.getElementById("glassCheck").checked = false;
  document.querySelector('input[name="bgMode"][value="default"]').checked = true;
  document.getElementById("fileName").textContent = "未选择图片文件";
  document.getElementById("opacitySlider").value = "65";
  document.getElementById("sliderLabel").textContent = "壁纸遮罩暗度: 65% (保护前景文字高对比清晰度)";
  render();
});

document.getElementById("doneBtn").addEventListener("click", () => {
  document.getElementById("statusTip").textContent += " · 已保存";
});

render();
