async function browserMonitor(page) {
  page.setDefaultTimeout(6500)
  const checks = []
  const check = (ok, label) => {
    if (!ok) throw Error(label)
    checks.push(label)
  }
  const pane = page.locator('.pane:not([hidden]) .monitor-panel')
  const button = (name, root = pane) => root.getByRole('button', { name, exact: true })
  const open = async (connection) => {
    if (connection) await button(connection, page.locator('aside')).click()
    await button('性能监控', page.locator('header')).click()
    await pane.locator('.monitor-metrics strong').first().waitFor()
  }
  const section = (text) => pane.locator('.monitor-nav button').filter({ hasText: text }).click()
  await page.setViewportSize({ width: 1380, height: 850 })
  await page.locator('aside .leaf.current').waitFor()
  await open()
  const rows = pane.locator('tbody tr')
  check((await rows.count()) === 3, '活跃会话')
  check((await pane.innerText()).includes('UPDATE orders'), 'SQL 文本')
  await pane.getByLabel('自动刷新间隔').selectOption('2')
  const clock = pane.locator('.monitor-time')
  const before = await clock.innerText()
  await page.waitForFunction(
    (t) => document.querySelector('.pane:not([hidden]) .monitor-time')?.textContent !== t,
    before,
  )
  check(
    (await pane.innerText()).includes('QPS') && (await pane.innerText()).includes('TPS'),
    '定时采样与速率',
  )
  await button('暂停').click()
  const paused = await clock.innerText()
  await page.waitForTimeout(2200)
  check((await clock.innerText()) === paused, '暂停后不刷新')
  await button('刷新').click()
  await page.waitForFunction(
    (t) => document.querySelector('.pane:not([hidden]) .monitor-time')?.textContent !== t,
    paused,
  )
  check((await clock.innerText()) !== paused, '暂停时手动刷新')
  await button('ID').click()
  check((await rows.first().innerText()).includes('365'), 'ID 倒序')
  const filter = pane.getByLabel('筛选监控记录')
  await filter.fill('REPORT')
  check((await rows.count()) === 1, '按用户筛选')
  await filter.clear()
  await section('锁等待')
  check((await rows.first().innerText()).includes('218'), '等待和阻塞 ID')
  await section('慢查询')
  check((await pane.innerText()).includes('performance_schema'), 'MySQL 摘要')
  await button('平均耗时 (ms)').click()
  await button('平均耗时 (ms)').click()
  check((await rows.first().innerText()).includes('52.8'), '按耗时排序')
  await pane.locator('.monitor-sql').first().click()
  const modal = page.getByRole('dialog')
  check((await modal.innerText()).includes('SELECT'), 'SQL 详情')
  await button('关闭对话框', modal).click()
  await section('活跃会话')
  for (const action of ['取消查询', '终止会话']) {
    await button(action).first().click()
    check(await button('确认模拟执行', modal).isDisabled(), action + '需勾选')
    const count = await rows.count()
    await button('返回', modal).click()
    check((await rows.count()) === count, action + '可撤销确认')
    await button(action).first().click()
    await modal.getByRole('checkbox').check()
    await button('确认模拟执行', modal).click()
    await modal.waitFor({ state: 'hidden' })
    check((await rows.count()) === count - 1, action + '执行后更新')
  }
  await button('继续').click()
  for (const theme of ['曜石黑', '晴空白', '竹青绿', '深海蓝']) {
    await page.locator('.theme > button').click()
    await button(theme, page).click()
    check(await pane.isVisible(), theme)
  }
  await page.setViewportSize({ width: 820, height: 600 })
  check(await page.locator('header').evaluate((el) => el.scrollWidth <= el.clientWidth), '窄屏工具栏')
  check(await pane.evaluate((el) => el.scrollWidth <= el.clientWidth), '窄屏面板')
  await open('PostgreSQL 数据分析库')
  await section('慢查询')
  check((await pane.innerText()).includes('pg_stat_statements'), 'PG 语句统计')
  await open('SQLite 本地开发库')
  check(
    (await pane.innerText()).includes('日志模式') && !(await button('终止会话').count()),
    'SQLite 只读信息',
  )
  await open('Redis Redis 集群演示')
  check(
    (await pane.innerText()).includes('键命中率') && (await pane.innerText()).includes('SLOWLOG'),
    'Redis 监控',
  )
  await open('MongoDB 文档演示')
  check(
    (await pane.innerText()).includes('常驻内存') &&
      (await rows.count()) === 2 &&
      !(await button('终止会话').count()),
    'MongoDB 当前操作',
  )
  await section('锁等待')
  check((await rows.count()) === 1, 'MongoDB 锁等待')
  return checks
}
