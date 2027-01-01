"use strict";

const manifest = JSON.parse(document.getElementById("gallery-data").textContent);
const examples = manifest.examples;
const categoryIcons = ["▦", "▥", "◒", "◎", "⌁", "▤"];
const categoryNames = ["全部图表", ...new Set(examples.map(example => example.category))];
let category = "全部图表";
let query = "";
let preview = examples.some(example => example.raster_backend === "wgpu") ? "png" : "svg";
let visible = examples;
let current = null;
const grid = document.getElementById("grid");
const dialog = document.getElementById("viewer");

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function imagePath(example) {
  return preview === "png" && example.png ? example.png : example.svg;
}

function exportLinks(example) {
  const links = element("div", "exports");
  for (const format of ["svg", "png", "pdf"]) {
    if (!example[format]) continue;
    const link = element("a", "", format.toUpperCase());
    link.href = example[format];
    link.download = example[format];
    link.setAttribute("aria-label", `下载${example.title} ${format.toUpperCase()}`);
    links.append(link);
  }
  return links;
}

for (const [index, name] of categoryNames.entries()) {
  const button = element("button", "category");
  button.type = "button";
  const count = name === "全部图表" ? examples.length : examples.filter(example => example.category === name).length;
  button.append(element("span", "category-icon", categoryIcons[index]), element("span", "", name), element("span", "", String(count)));
  button.addEventListener("click", () => { category = name; render(); });
  button.dataset.category = name;
  document.getElementById("categories").append(button);
}

function render() {
  visible = examples.filter(example => (category === "全部图表" || category === example.category)
    && `${example.id} ${example.title} ${example.description} ${example.category}`.toLowerCase().includes(query));
  document.getElementById("section-title").textContent = category;
  document.getElementById("result-count").textContent = `${visible.length} 个示例`;
  document.getElementById("empty").hidden = visible.length !== 0;
  for (const button of document.querySelectorAll(".category")) {
    button.classList.toggle("active", button.dataset.category === category);
    button.setAttribute("aria-pressed", String(button.dataset.category === category));
  }
  for (const format of ["svg", "png"]) {
    const button = document.getElementById(`show-${format}`);
    button.classList.toggle("active", preview === format);
    button.setAttribute("aria-pressed", String(preview === format));
  }
  grid.replaceChildren();
  for (const example of visible) {
    const card = element("article", "card");
    const button = element("button", "card-preview");
    button.type = "button";
    button.setAttribute("aria-label", `放大查看${example.title}`);
    const image = element("img");
    image.src = imagePath(example);
    image.alt = example.title;
    image.loading = "lazy";
    image.decoding = "async";
    image.width = example.width;
    image.height = example.height;
    button.append(image);
    button.addEventListener("click", () => show(example));
    const info = element("div", "card-info");
    const heading = element("div", "card-heading");
    heading.append(element("h3", "", example.title), element("span", "tag", example.category));
    const bottom = element("div", "card-bottom");
    const left = element("div", "exports");
    if (example.raster_backend) left.append(element("span", "raster-label", example.raster_backend));
    left.append(exportLinks(example));
    const source = element("a", "source", "Rust ↗");
    source.href = example.source;
    source.target = "_blank";
    source.rel = "noopener";
    source.setAttribute("aria-label", `查看${example.title}的 Rust 源码`);
    bottom.append(left, source);
    info.append(heading, element("code", "card-id", example.id), element("p", "card-description", example.description), bottom);
    card.append(button, info);
    grid.append(card);
  }
}

function show(example) {
  current = example;
  document.getElementById("viewer-title").textContent = `${example.title} · ${example.id}`;
  const image = document.getElementById("viewer-image");
  image.src = imagePath(example);
  image.alt = example.title;
  const backend = preview === "png" && example.png ? `PNG / ${example.raster_backend}` : "SVG";
  document.getElementById("viewer-description").textContent = `${example.description}  预览：${backend}`;
  document.getElementById("viewer-links").replaceChildren(exportLinks(example));
  document.getElementById("previous").disabled = visible.length < 2;
  document.getElementById("next").disabled = visible.length < 2;
  if (!dialog.open) dialog.showModal();
}

function move(offset) {
  const position = visible.indexOf(current);
  if (position >= 0 && visible.length) show(visible[(position + offset + visible.length) % visible.length]);
}

document.getElementById("search").addEventListener("input", event => { query = event.target.value.trim().toLowerCase(); render(); });
document.getElementById("reset").addEventListener("click", () => { category = "全部图表"; query = ""; document.getElementById("search").value = ""; render(); });
for (const format of ["svg", "png"]) {
  document.getElementById(`show-${format}`).addEventListener("click", () => { preview = format; render(); });
}
document.getElementById("show-png").disabled = !examples.some(example => example.png);
document.getElementById("close-viewer").addEventListener("click", () => dialog.close());
document.getElementById("previous").addEventListener("click", () => move(-1));
document.getElementById("next").addEventListener("click", () => move(1));
dialog.addEventListener("click", event => { if (event.target === dialog && (event.clientX < dialog.getBoundingClientRect().left || event.clientX > dialog.getBoundingClientRect().right || event.clientY < dialog.getBoundingClientRect().top || event.clientY > dialog.getBoundingClientRect().bottom)) dialog.close(); });
dialog.addEventListener("keydown", event => {
  if (event.key === "ArrowLeft") { event.preventDefault(); move(-1); }
  if (event.key === "ArrowRight") { event.preventDefault(); move(1); }
});

document.getElementById("chart-count").textContent = String(examples.length).padStart(2, "0");
document.getElementById("category-count").textContent = String(categoryNames.length - 1);
document.getElementById("format-count").textContent = String(new Set(examples.flatMap(example => ["svg", "png", "pdf"].filter(format => example[format]))).size).padStart(2, "0");

for (const table of manifest.tables) {
  const details = element("details", "dataset");
  const summary = element("summary", "", table.title);
  summary.append(element("span", "", `${table.total_rows} 行 × ${table.columns.length} 列`));
  const wrapper = element("div", "table-wrapper");
  const tableElement = element("table");
  const tableHead = element("thead");
  const header = element("tr");
  for (const name of table.columns) {
    const cell = element("th", "", name);
    cell.scope = "col";
    header.append(cell);
  }
  tableHead.append(header);
  const body = element("tbody");
  for (const row of table.rows) {
    const rowElement = element("tr");
    for (const value of row) rowElement.append(element("td", "", value));
    body.append(rowElement);
  }
  tableElement.append(tableHead, body);
  const note = element("div", "table-note");
  note.append(element("span", "", `显示前 ${table.rows.length} 行 / 共 ${table.total_rows} 行`));
  const download = element("a", "", "下载完整 CSV ↓");
  download.href = table.csv;
  download.download = `${table.id}.csv`;
  note.append(download);
  wrapper.append(tableElement, note);
  details.append(summary, wrapper);
  document.getElementById("tables").append(details);
}

render();
