async function browserSync(page) {
  page.setDefaultTimeout(8000)
  const checks = []
  const check = (ok, name) => {
    if (!ok) throw Error(name)
    checks.push(name)
  }
  const pane = page.locator('.pane:not([hidden])')
  const button = (name, root = pane) => root.getByRole('button', { name, exact: true })
  const label = (name) => pane.getByLabel(name, { exact: true })
  const click = (name) => button(name).click()
  const modal = page.getByRole('dialog')
  const item = (text) => pane.locator('.sync-diff').filter({ hasText: text }).getByRole('checkbox')
  const select = (name, value) => label(name).selectOption(value)
  const report = pane.getByRole('status')
  const confirm = async () => {
    const ok = button('确认模拟执行', modal)
    check(await ok.isDisabled(), '二次确认默认关闭')
    await modal.getByRole('checkbox').check()
    await ok.click()
    await report.waitFor()
  }
  await page.setViewportSize({ width: 1380, height: 850 })
  await page.locator('aside .leaf.current').waitFor()
  await button('数据同步', page.locator('header')).click()
  check(
    (await label('源库').inputValue()) === 'shop_db' && (await label('目标库').inputValue()) === 'report_db',
    '同连接不同库',
  )
  await click('开始对比')
  await item('daily_stats').waitFor()
  check(!(await item('daily_stats').isChecked()) && !(await item('legacy_tag').isChecked()), '删除默认关闭')
  check(
    !(await item('idx_orders_status').isChecked()) && (await item('idx_orders_created').isChecked()),
    '索引变更默认关闭',
  )
  check(
    (await item('fk_products_category_id').isChecked()) && (await item('email').isChecked()),
    '列和外键新增',
  )
  check((await pane.locator('.sync-list').innerText()).includes('DEFAULT 0'), '列默认值')
  await page.screenshot({ path: 'output/playwright/sync-schema.png' })
  for (const [from, to] of [
    ['深海蓝', '曜石黑'],
    ['曜石黑', '晴空白'],
    ['晴空白', '竹青绿'],
    ['竹青绿', '深海蓝'],
  ]) {
    await button(from, page).click()
    await button(to, page).click()
    check((await item('email').isChecked()) && (await pane.isVisible()), to + ' 保留选择')
  }
  await click('删除 3')
  check((await pane.getByRole('checkbox').count()) === 3, '按类型筛选')
  await label('筛选差异').fill('daily')
  check((await pane.getByRole('checkbox').count()) === 1, '按名称筛选')
  await item('daily_stats').check()
  await click('生成同步脚本')
  const editor = label('同步 SQL')
  const sql = await editor.inputValue()
  check(
    sql.includes('CREATE TABLE `reviews`') &&
      sql.includes('ALTER TABLE `customers`') &&
      sql.includes('DROP TABLE `daily_stats`') &&
      !sql.includes('legacy_tag'),
    '勾选差异生成脚本',
  )
  await editor.fill(sql + '\nDELETE FROM orders;')
  await click('检查并执行')
  await modal.getByText(/缺少有效 WHERE/).waitFor()
  check((await modal.innerText()).includes('破坏性操作'), '编辑后重新检查 DROP 和 DELETE')
  await confirm()
  check(
    (await report.innerText()).includes('未执行 SQL') && (await pane.locator('.sync-result').count()) === 6,
    '逐条模拟报告',
  )
  await click('重新对比')
  await item('daily_stats').waitFor()
  check(!(await item('daily_stats').isChecked()), '模拟后目录不变')
  await click('数据同步')
  await label('目标表').locator('option:checked').filter({ hasText: 'orders' }).waitFor({ state: 'attached' })
  await label('每表上限').fill('100')
  await click('比对数据')
  check((await pane.getByRole('alert').innerText()).includes('上限'), '截断拒绝')
  await label('每表上限').fill('1000')
  await click('比对数据')
  const counts = pane.locator('.sync-counts')
  check((await counts.innerText()).match(/新增 4[\s\S]*更新 3[\s\S]*删除 2/), '主键差异统计')
  check((await pane.locator('.sync-row:not(.sync-labels)').count()) === 9, '样本行')
  const del = pane.getByRole('checkbox', { name: /删除目标独有行/ })
  check(!(await del.isChecked()), '删除默认不执行')
  await click('预览参数化 SQL')
  const list = pane.locator('.sync-list')
  check(
    (await list.innerText()).includes('INSERT INTO') &&
      (await list.innerText()).includes('UPDATE') &&
      !(await list.innerText()).includes('DELETE FROM'),
    '只预览选定的 DML',
  )
  await page.screenshot({ path: 'output/playwright/sync-rows.png' })
  await click('执行同步（7）')
  await confirm()
  check((await report.innerText()).includes('删除 0'), '默认保留目标独有行')
  await click('重新对比')
  await del.check()
  await click('预览参数化 SQL')
  check((await list.innerText()).includes('DELETE FROM `orders` WHERE `id` = ?'), '显式删除绑定主键')
  await click('执行同步（9）')
  await confirm()
  check((await report.innerText()).includes('删除 2'), '显式确认后模拟删除')
  await select('源库', 'test_db')
  await select('源表', { label: 'notes' })
  await label('目标表').locator('option:checked').filter({ hasText: 'notes' }).waitFor({ state: 'attached' })
  await click('比对数据')
  await pane.getByText(/无主键表仅支持/).waitFor()
  check((await del.isDisabled()) && (await button('执行同步（0）').isDisabled()), '重复无主键表仅全量预览')
  await click('结构对比')
  await select('源库', 'shop_db')
  await select('目标库', 'shop_db')
  check(await button('开始对比').isDisabled(), '同库禁用')
  await select('目标连接', 'analytics')
  await click('开始对比')
  check((await pane.locator('details').innerText()).includes('DATETIME → TIMESTAMP'), '跨连接与跨方言映射')
  await select('源库', 'report_db')
  await click('开始对比')
  await item('daily_stats').waitFor()
  check(!(await item('daily_stats').isChecked()), '跨方言建表草稿默认关闭')
  await item('daily_stats').check()
  await click('生成同步脚本')
  check(
    (await editor.inputValue()).includes('CREATE TABLE "public"."daily_stats"'),
    '跨方言按目标模式和标识符生成',
  )
  await click('返回差异')
  await page.setViewportSize({ width: 820, height: 600 })
  check(
    (await page.locator('header').evaluate((el) => el.scrollWidth <= el.clientWidth)) &&
      (await pane.locator('.sync-panel').evaluate((el) => el.scrollWidth <= el.clientWidth)),
    '紧凑窗口',
  )
  await button('MongoDB 文档演示', page.locator('aside')).click()
  check(await button('数据同步', page.locator('header')).isDisabled(), '非关系连接禁用入口')
  return checks
}
