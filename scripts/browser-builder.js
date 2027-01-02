async function browserBuilder(page) {
  page.setDefaultTimeout(8000)
  const checks = []
  const check = (ok, name) => {
    if (!ok) throw Error(name)
    checks.push(name)
  }
  const pane = page.locator('.pane:not([hidden])')
  const button = (name, root = pane) => root.getByRole('button', { name, exact: true })
  const click = (name) => button(name).click()
  const label = (name) => pane.getByLabel(name, { exact: true })
  const preview = () => pane.locator('.builder-preview pre').textContent()
  const choice = (name, value, i = 0) => label(name).nth(i).selectOption(value)
  const fld = (table, name) => JSON.stringify([table, name])
  const open = () => button('查询构建器', page.locator('header')).click()
  const rows = pane.locator('tbody tr')
  await page.locator('aside .leaf.current').waitFor()
  await open()
  check((await preview()).includes('FROM `orders` t0'), '默认主表和 MySQL 引用')
  await click('清空')
  await pane.getByText(/请选择 1–2048 列/).waitFor()
  check(await button('执行查询').isDisabled(), '空选列校验')
  await label('t0.id').check()
  await label('t0.amount').check()
  const option = label('连接表').locator('option').filter({ hasText: '外键 · customers' }).first()
  await choice('连接表', await option.getAttribute('value'))
  await click('添加连接')
  await label('t1.name').check()
  check((await preview()).includes('INNER JOIN `customers` t1 ON t0.`customer_id` = t1.`id`'), '外键建议')
  await choice('连接类型', 'left')
  await click('添加条件组')
  await choice('条件列', fld(0, 'status'))
  await label('条件值').first().fill('已完成')
  await click('添加条件')
  await choice('条件列', fld(0, 'status'), 1)
  await label('条件值').nth(1).fill('配送中')
  await choice('组内关系', 'OR')
  await click('添加条件组')
  await choice('条件列', fld(0, 'amount'), 2)
  await choice('运算符', 'ge', 2)
  await label('条件值').nth(2).fill('500')
  await click('添加排序')
  await choice('排序列', fld(0, 'amount'))
  await choice('排序方向', 'DESC')
  await label('行数上限').fill('1001')
  await pane.getByText('行数上限应为 1–1000', { exact: false }).waitFor()
  check(await button('填入编辑器').isDisabled(), '行数上限')
  await label('行数上限').fill('5')
  const sql = await preview()
  check(
    sql.includes('LEFT JOIN') &&
      sql.includes('WHERE (t0.`status` = ? OR t0.`status` = ?) AND (t0.`amount` >= ?)') &&
      sql.includes('ORDER BY t0.`amount` DESC') &&
      sql.endsWith('LIMIT 5 OFFSET 0'),
    '分组、排序及 LIMIT',
  )
  for (const [from, to] of [
    ['深海蓝', '曜石黑'],
    ['曜石黑', '晴空白'],
    ['晴空白', '竹青绿'],
    ['竹青绿', '深海蓝'],
  ]) {
    await button(from, page).click()
    await button(to, page).click()
    check((await preview()) === sql && (await pane.isVisible()), to + ' 保留设置')
  }
  await page.screenshot({ path: 'output/playwright/builder.png' })
  await click('执行查询')
  await rows.first().waitFor()
  const output = await rows.allInnerTexts()
  check(
    output.length === 5 && output[0].includes('14999') && output[0].includes('林晓雨'),
    '绑定参数执行和结果集',
  )
  await click('返回构建器')
  await click('填入编辑器')
  check((await pane.locator('.query-bindings').innerText()).includes('已完成'), '编辑器保留参数')
  await click('运行')
  await rows.first().waitFor()
  check(JSON.stringify(await rows.allInnerTexts()) === JSON.stringify(output), '编辑器执行结果一致')
  const editor = pane.getByRole('textbox', { name: 'SQL 编辑器' })
  await editor.click()
  await page.keyboard.press('Control+End')
  await page.keyboard.insertText(' LIMIT 1')
  await click('运行')
  check((await pane.getByRole('alert').innerText()).includes('解除绑定'), '编辑后阻止错绑')
  await click('清空')
  check(!(await pane.locator('.query-bindings').count()), '清空时释放绑定')
  await button('查询构建器', page.locator('.tabs')).click()
  await label('条件值').first().fill("O'Brien' OR 1=1 --")
  await label('条件值').nth(1).fill('不匹配')
  check(!(await preview()).includes("O'Brien"), '值不进入 SQL')
  await click('执行查询')
  await pane.getByText('共 0 行', { exact: true }).waitFor()
  check((await rows.count()) === 0, '引号与 SQL 片段作为数据')
  await click('返回构建器')
  await page.setViewportSize({ width: 820, height: 600 })
  check(
    (await page.locator('header').evaluate((h) => h.scrollWidth <= h.clientWidth)) &&
      (await pane.locator('.builder-rules').evaluate((h) => h.scrollWidth <= h.clientWidth)),
    '紧凑窗口',
  )
  await choice('主表', JSON.stringify(['', 'orders']))
  await button('删除条件组').last().click()
  await button('删除条件组').first().click()
  await click('删除排序')
  await click('清空')
  await label('t0.status').check()
  await label('t0.amount').check()
  await choice('t0.amount 聚合', 'SUM')
  check((await preview()).includes('GROUP BY t0.`status`'), '自动分组')
  await click('执行查询')
  await rows.first().waitFor()
  check((await rows.count()) === 4, '聚合结果')
  await click('返回构建器')
  await choice('主表', JSON.stringify(['', 'payments']))
  const other = label('连接表').locator('option').filter({ hasText: '手动 · orders' }).first()
  await choice('连接表', await other.getAttribute('value'))
  await click('添加连接')
  await pane.getByText('请选择连接列', { exact: true }).last().waitFor()
  check(await button('执行查询').isDisabled(), '未完成的手动连接')
  await choice('来源列', fld(0, 'order_id'))
  await choice('连接列', 'id')
  check((await preview()).includes('t0.`order_id` = t1.`id`'), '手动选择关联列')
  await click('添加条件组')
  await choice('运算符', 'notNull')
  await click('添加条件组')
  await choice('组间关系', 'OR')
  check((await preview()).includes('IS NOT NULL) OR ('), '空值判断与组间 OR')
  await page.setViewportSize({ width: 1440, height: 900 })
  for (const [db, marker] of [
    ['PostgreSQL 数据分析库', '$1'],
    ['SQLite 本地开发库', '?'],
  ]) {
    await button(db, page.locator('aside')).click()
    await open()
    await choice('主表', JSON.stringify(['', 'orders']))
    await click('添加条件组')
    await label('条件值').fill('10286')
    check((await preview()).includes('t0."id" = ' + marker), db + ' 方言')
    await click('执行查询')
    await rows.first().waitFor()
    check((await rows.count()) === 1 && (await rows.first().innerText()).includes('林晓雨'), db + ' 执行')
  }
  await button('MongoDB 文档演示', page.locator('aside')).click()
  check(
    (await button('查询构建器', page.locator('header')).isDisabled()) &&
      (await button('ER 图', page.locator('header')).isDisabled()),
    '非关系连接禁用工具',
  )
  return checks
}
