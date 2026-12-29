// The scripts that webkit_viewport.swift runs in the page. The build embeds this
// file in the helper, which calls one function at a time.

function documentHeight() {
  return Math.max(
    document.documentElement.scrollHeight,
    document.body ? document.body.scrollHeight : 0,
    document.documentElement.offsetHeight,
    window.innerHeight
  );
}

function readiness() {
  return {
    height: documentHeight(),
    fontsReady: !document.fonts || document.fonts.status === "loaded",
    imagesReady: Array.from(document.images).every(img => img.complete)
  };
}

// Collect a bounded, scroll-positioned text fallback once at startup.
// These offsets come from the same DOM as the WebKit snapshots,
// avoiding proportional source-line guesses during fast scrolling.
function outline() {
  const root = document.querySelector('article, .markdown-body') || document.body;
  const elements = Array.from(
    root.querySelectorAll('h1,h2,h3,h4,h5,h6,p,li,pre,table,img')
  );
  const stride = Math.max(1, Math.ceil(elements.length / 12000));
  const items = [];
  for (let i = 0; i < elements.length; i += stride) {
    const el = elements[i];
    // Parent list/code/table blocks already contain child content.
    const parent = el.parentElement;
    if (parent && parent.closest('li,pre,table')) continue;
    const rect = el.getBoundingClientRect();
    if (rect.height < 1 || rect.width < 1) continue;
    const tag = el.tagName.toLowerCase();
    let text = tag === 'img'
      ? '[image] ' + (el.getAttribute('alt') || '')
      : (el.textContent || '');
    text = text.replace(/\s+/g, ' ').trim().slice(0, 160);
    if (!text) continue;
    if (/^h[1-6]$/.test(tag)) {
      text = '#'.repeat(Number(tag[1])) + ' ' + text;
    } else if (tag === 'li') {
      text = '• ' + text;
    } else if (tag === 'pre') {
      text = '[code] ' + text;
    } else if (tag === 'table') {
      text = '[table] ' + text;
    }
    const style = window.getComputedStyle(el);
    // Code keeps its own line breaks and indentation so the preview
    // has the same shape as the WebKit tile it stands in for.
    const code = tag === 'pre' ? {
      lines: (el.textContent || '').replace(/\t/g, '    ').split('\n')
        .slice(0, 400).map(line => line.slice(0, 240)),
      paddingLeft: parseFloat(style.paddingLeft) || 0,
      paddingTop: parseFloat(style.paddingTop) || 0
    } : {};
    while (code.lines && code.lines.length && !code.lines[code.lines.length - 1].trim()) {
      code.lines.pop();
    }
    const normalizedColor = value => {
      if (value.startsWith('rgba(') &&
          Number(value.slice(value.lastIndexOf(',') + 1).replace(')', '').trim()) === 0) {
        return '';
      }
      const match = value.match(/^rgba?\((\d+),\s*(\d+),\s*(\d+)/);
      return match ? '#' + [match[1], match[2], match[3]]
        .map(n => Number(n).toString(16).padStart(2, '0')).join('') : '';
    };
    // Tables keep their cell grid and images their file, so the
    // preview shows the same structure as the WebKit tile.
    const table = tag === 'table' ? {
      // el.rows excludes the rows of nested tables.
      cells: Array.from(el.rows).flatMap(row => Array.from(row.cells))
        .slice(0, 400).map(cell => {
        const box = cell.getBoundingClientRect();
        const cellStyle = window.getComputedStyle(cell);
        return {
          x: Math.round(box.left + window.scrollX),
          y: Math.round(box.top + window.scrollY),
          width: Math.round(box.width),
          height: Math.round(box.height),
          text: (cell.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 120),
          header: cell.tagName === 'TH',
          paddingLeft: parseFloat(cellStyle.paddingLeft) || 0,
          align: cellStyle.textAlign,
          background: normalizedColor(cellStyle.backgroundColor) ||
            normalizedColor(window.getComputedStyle(cell.parentElement).backgroundColor),
          border: normalizedColor(cellStyle.borderTopColor)
        };
      })
    } : {};
    const image = tag === 'img' ? { src: el.currentSrc || el.src || '' } : {};
    items.push({
      y: Math.round(rect.top + window.scrollY),
      x: Math.round(rect.left + window.scrollX),
      width: Math.round(rect.width),
      height: Math.round(rect.height),
      text,
      tag,
      fontSize: parseFloat(style.fontSize) || 16,
      lineHeight: parseFloat(style.lineHeight) || 24,
      weight: parseInt(style.fontWeight, 10) || 400,
      color: normalizedColor(style.color),
      background: normalizedColor(style.backgroundColor),
      ...code,
      ...table,
      ...image
    });
  }
  return {
    background: (() => {
      const background = window.getComputedStyle(document.body).backgroundColor;
      const match = background.match(/^rgba?\((\d+),\s*(\d+),\s*(\d+)/);
      return match ? '#' + [match[1], match[2], match[3]]
        .map(n => Number(n).toString(16).padStart(2, '0')).join('') : '#ffffff';
    })(),
    items
  };
}

// An intentional DOM-selection/clipboard bridge experiment, not mouse selection.
function select() {
  const node = document.querySelector("article p, p, h1, body");
  if (!node) return "";
  const range = document.createRange();
  range.selectNodeContents(node);
  const selection = window.getSelection();
  selection.removeAllRanges();
  selection.addRange(range);
  return selection.toString().slice(0, 4096);
}

// The link at a page position while the page is scrolled to `scrollY`, or the
// given one, and where a #fragment leads.
function link(x, y, scrollY, href) {
  let found = href;
  if (found === null) {
    window.scrollTo({ top: scrollY, behavior: "instant" });
    const hit = document.elementFromPoint(x, y - window.scrollY);
    found = hit?.closest("a[href]")?.getAttribute("href") ?? null;
  }
  const result = { href: found, target: null };
  if (!found?.trim().startsWith("#")) return result;
  let name = found.trim().slice(1);
  try { name = decodeURIComponent(name); } catch {}
  let element = ["user-content-" + name, name, "user-content-" + name.toLowerCase()]
    .map((id) => document.getElementById(id))
    .find(Boolean);
  if (!element) {
    if (name === "" || name.toLowerCase() === "top") result.target = 0;
    return result;
  }
  // Content of a closed <details> has no position; its <details> does.
  for (let closed; (closed = element.parentElement?.closest("details:not([open])"));) {
    element = closed;
  }
  result.target = element.getBoundingClientRect().top + window.scrollY;
  return result;
}
