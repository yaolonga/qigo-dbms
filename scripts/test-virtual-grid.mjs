import assert from 'node:assert/strict'
import test from 'node:test'
import { moveCell, virtualWindow } from '../src/virtualGrid.ts'

test('empty, invalid and fractional row counts', () => {
  for (const count of [0, -1, NaN, Infinity, 0.9])
    assert.deepEqual(virtualWindow(100, 60, 30, count), { start: 0, end: 0, top: 0, bottom: 0 })
  assert.deepEqual(virtualWindow(100, 60, 30, 1.9), { start: 0, end: 1, top: 0, bottom: 0 })
  assert.ok(Number.isFinite(virtualWindow(0, 36, 36, Number.MAX_VALUE).bottom))
})

test('the end is exclusive, a partial row at either edge is visible', () => {
  assert.deepEqual(virtualWindow(60, 90, 30, 10, 0), { start: 2, end: 5, top: 60, bottom: 150 })
  assert.deepEqual(virtualWindow(60.5, 90, 30, 10, 0), { start: 2, end: 6, top: 60, bottom: 120 })
  assert.deepEqual(virtualWindow(5, 1, 12.5, 4, 0), { start: 0, end: 1, top: 0, bottom: 37.5 })
})

test('scroll clamps to the first or last full viewport', () => {
  for (const top of [-1, -Infinity, NaN])
    assert.deepEqual(virtualWindow(top, 66, 33, 10, 1), { start: 0, end: 3, top: 0, bottom: 231 })
  for (const top of [264, 3000, Infinity])
    assert.deepEqual(virtualWindow(top, 66, 33, 10, 1), { start: 7, end: 10, top: 231, bottom: 0 })
})

test('a hidden panel keeps one row for measurement, a tall viewport shows all rows', () => {
  for (const viewport of [0, -3, NaN])
    assert.deepEqual(virtualWindow(36, viewport, 36, 4, 0), { start: 1, end: 2, top: 36, bottom: 72 })
  for (const viewport of [144, 1000, Infinity])
    assert.deepEqual(virtualWindow(75, viewport, 36, 4, 0), { start: 0, end: 4, top: 0, bottom: 0 })
})

test('invalid row heights use the normal 36px height', () => {
  for (const height of [0, -1, NaN, Infinity, Number.MAX_VALUE])
    assert.deepEqual(virtualWindow(72, 72, height, 10, 0), { start: 2, end: 4, top: 72, bottom: 216 })
})

test('overscan defaults to six, clips to bounds and ignores invalid counts', () => {
  assert.deepEqual(virtualWindow(360, 360, 36, 1000), { start: 4, end: 26, top: 144, bottom: 35064 })
  assert.deepEqual(virtualWindow(60, 30, 30, 5, 1.5), { start: 1, end: 4, top: 30, bottom: 30 })
  assert.deepEqual(virtualWindow(60, 30, 30, 5, 30), { start: 0, end: 5, top: 0, bottom: 0 })
  for (const extra of [-2, NaN, Infinity])
    assert.deepEqual(virtualWindow(60, 30, 30, 5, extra), { start: 2, end: 3, top: 60, bottom: 60 })
})

test('every viewport is covered and spacer heights preserve the full scroll extent', () => {
  for (const count of [1, 10, 50, 200, 201, 1000, 1000000])
    for (const height of [12.5, 33, 36])
      for (const viewport of [1, 33, 200, 360, 5000])
        for (const extra of [0, 1, 6, 200])
          for (const offset of [-1, 0, 0.5, height, height * 4.5, (count * height) / 2, count * height]) {
            const { start, end, top, bottom } = virtualWindow(offset, viewport, height, count, extra)
            const y = Math.max(0, Math.min(offset, count * height - viewport))
            assert.ok(Number.isInteger(start) && Number.isInteger(end))
            assert.ok(0 <= start && start < end && end <= count)
            assert.ok(top <= y && end * height >= Math.min(y + viewport, count * height))
            assert.ok(end - start <= Math.ceil(viewport / height) + 1 + 2 * extra)
            assert.equal(top, start * height)
            assert.equal(top + (end - start) * height + bottom, count * height)
          }
})

test('navigation uses the entire page and stops at row and column boundaries', () => {
  const move = (focus, key, control = false) => moveCell(focus, key, control, 200, 3, 10)
  assert.deepEqual(move(undefined, 'ArrowDown'), [0, 0])
  assert.deepEqual(move([0, 0], 'ArrowUp'), [0, 0])
  assert.deepEqual(move([0, 0], 'ArrowLeft'), [0, 0])
  assert.deepEqual(move([19, 1], 'ArrowDown'), [20, 1])
  assert.deepEqual(move([199, 2], 'ArrowRight'), [199, 2])
  assert.deepEqual(move([189, 1], 'PageDown'), [199, 1])
  assert.deepEqual(move([4, 2], 'PageUp'), [0, 2])
  assert.deepEqual(move([120, 1], 'Home'), [120, 0])
  assert.deepEqual(move([120, 1], 'End'), [120, 2])
  assert.deepEqual(move([120, 1], 'Home', true), [0, 0])
  assert.deepEqual(move([120, 1], 'End', true), [199, 2])
})

test('non-navigation keys, shortcuts and empty grids do not move focus', () => {
  assert.equal(moveCell(undefined, 'ArrowDown', false, 0, 2, 4), undefined)
  assert.equal(moveCell(undefined, 'End', false, 10, 0, 4), undefined)
  assert.equal(moveCell([1, 1], 'ArrowUp', true, 10, 2, 4), undefined)
  assert.equal(moveCell([1, 1], 'Tab', false, 10, 2, 4), undefined)
})
