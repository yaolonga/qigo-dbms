async function browserEr(page) {
  page.setDefaultTimeout(6000)
  const checks = []
  const check = (ok, name) => {
    if (!ok) throw Error(name)
    checks.push(name)
  }
  const btn = (name) => page.getByRole('button', { name, exact: true })
  const open = () => page.locator('header').getByRole('button', { name: 'ER 图' }).click()
  const pane = page.locator('.pane:not([hidden])')
  const node = (name) => pane.getByRole('button', { name, exact: true })
  const count = () => pane.locator('.er-node').count()
  await page.locator('aside .leaf.current').waitFor()
  await open()
  await node('orders').waitFor()
  check((await count()) === 8 && (await pane.locator('.er-edge').count()) === 7, '八表七关系')
  check(
    (await node('orders').textContent()).includes('FK') &&
      (await node('orders').textContent()).includes('PK'),
    '键标记',
  )
  const edges = pane.locator('.er-edge')
  check(
    (await edges.filter({ hasText: 'payments → orders' }).locator('text').first().textContent()) === '1' &&
      (await edges.filter({ hasText: 'order_items → orders' }).locator('text').first().textContent()) === 'N',
    '一对一和一对多',
  )
  for (const [from, to] of [
    ['深海蓝', '曜石黑'],
    ['曜石黑', '晴空白'],
    ['晴空白', '竹青绿'],
    ['竹青绿', '深海蓝'],
  ]) {
    await btn(from).click()
    await btn(to).click()
    const fit = await pane.locator('.er-canvas').evaluate((svg) => {
      const box = svg.getBoundingClientRect()
      return [...svg.querySelectorAll('.er-node')].every((n) => {
        const r = n.getBoundingClientRect()
        return (
          r.left >= box.left - 1 &&
          r.right <= box.right + 1 &&
          r.top >= box.top - 1 &&
          r.bottom <= box.bottom + 1
        )
      })
    })
    check(fit, to + ' 自动布局')
  }
  await page.screenshot({ path: 'output/playwright/er.png' })
  await node('orders').click()
  check(
    (await node('orders').getAttribute('aria-pressed')) === 'true' &&
      (await node('products').getAttribute('opacity')) !== '1',
    '高亮关联',
  )
  const order = node('orders'),
    pos = await order.boundingBox()
  await page.mouse.move(pos.x + 35, pos.y + 10)
  await page.mouse.down()
  await page.mouse.move(pos.x + 88, pos.y + 25, { steps: 5 })
  await page.mouse.up()
  check(Math.abs((await order.boundingBox()).x - pos.x - 53) < 2, '拖拽节点')
  const board = await pane.locator('.er-canvas').boundingBox()
  const transform = () => pane.locator('.er-canvas>g').getAttribute('transform')
  const before = await transform()
  await page.mouse.move(board.x + 3, board.y + 4)
  await page.mouse.down()
  await page.mouse.move(board.x + 42, board.y + 13)
  await page.mouse.up()
  check(before !== (await transform()), '平移画布')
  await btn('放大').click()
  check((await order.boundingBox()).width > pos.width, '缩放')
  await btn('布局').click()
  await pane.getByLabel('搜索定位表').fill('orders')
  await page.keyboard.press('Enter')
  await btn('仅看关联').click()
  await node('orders').waitFor()
  check((await count()) === 4, '定位并查看一跳子图')
  await btn('返回全部表').click()
  await node('users').waitFor()
  const event = page.waitForEvent('download')
  await btn('SVG').click()
  const file = await event
  await file.saveAs('output/playwright/er.svg')
  check(file.suggestedFilename() === 'ER.svg', '导出 SVG')
  await page.setViewportSize({ width: 860, height: 620 })
  check(await page.locator('header').evaluate((el) => el.scrollWidth <= el.clientWidth), '紧凑窗口')
  await btn('查询 1').click()
  const editor = pane.getByRole('textbox', { name: 'SQL 编辑器' })
  await editor.click()
  await page.keyboard.press('Control+a')
  await page.keyboard.insertText(
    Array.from(
      { length: 150 },
      (_, i) => 'CREATE TABLE z' + String(i).padStart(3, '0') + '(id INTEGER PRIMARY KEY, z148_id INTEGER);',
    ).join('\n'),
  )
  await btn('运行').click()
  await pane.locator('.spin').waitFor({ state: 'hidden' })
  await open()
  await btn('刷新关系').click()
  await pane.getByText('16 / 158 张表').waitFor()
  await pane.locator('.er-node').nth(15).waitFor()
  check((await count()) === 16, '大目录每页上限')
  await btn('下一页表').click()
  await pane.getByLabel('搜索定位表').fill('z149')
  await page.keyboard.press('Enter')
  await node('z149').waitFor()
  check((await node('z149').getAttribute('aria-pressed')) === 'true', '跨页定位')
  await pane.getByLabel('推断关系').check()
  check(
    (await pane.locator('.er-info').textContent()).includes('13 条推断') &&
      (await pane.locator('.er-edge').first().getByText('推断').count()) > 0,
    '推断标注',
  )
  await page.reload()
  return checks
}
