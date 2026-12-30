export const ROW_HEIGHT = 36

// All indices are page-relative. The end is exclusive and spacers are measured in CSS pixels.
export function virtualWindow(
  scrollTop: number,
  viewportHeight: number,
  rowHeight: number,
  totalRows: number,
  overscan = 6,
) {
  const count = Number.isFinite(totalRows)
    ? Math.min(Number.MAX_SAFE_INTEGER, Math.max(0, Math.floor(totalRows)))
    : 0
  if (!count) return { start: 0, end: 0, top: 0, bottom: 0 }

  const height = rowHeight > 0 && Number.isFinite(rowHeight * count) ? rowHeight : ROW_HEIGHT
  const extra = Number.isFinite(overscan) ? Math.max(0, Math.floor(overscan)) : 0
  // Keep a row mounted to measure when the panel is hidden or has just opened.
  const viewport = viewportHeight > 0 ? viewportHeight : height
  const maxScroll = Math.max(0, count * height - viewport)
  const offset = Math.min(maxScroll, Math.max(0, scrollTop || 0))
  const first = Math.min(count - 1, Math.floor(offset / height))
  const start = Math.max(0, first - extra)
  const end = Math.min(count, Math.max(first + 1, Math.ceil((offset + viewport) / height)) + extra)
  return { start, end, top: start * height, bottom: (count - end) * height }
}

export function moveCell(
  focus: [number, number] | undefined,
  key: string,
  control: boolean,
  rows: number,
  columns: number,
  pageRows: number,
): [number, number] | undefined {
  if (!rows || !columns) return
  const [row, col] = focus ?? [0, 0]
  if (key === 'Home') return [control ? 0 : row, 0]
  if (key === 'End') return [control ? rows - 1 : row, columns - 1]
  if (control) return
  switch (key) {
    case 'ArrowUp':
      return [Math.max(0, row - 1), col]
    case 'ArrowDown':
      return [focus ? Math.min(rows - 1, row + 1) : 0, col]
    case 'ArrowLeft':
      return [row, Math.max(0, col - 1)]
    case 'ArrowRight':
      return [row, focus ? Math.min(columns - 1, col + 1) : 0]
    case 'PageUp':
      return [Math.max(0, row - pageRows), col]
    case 'PageDown':
      return [Math.min(rows - 1, row + pageRows), col]
  }
}
