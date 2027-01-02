async function browserMongo(page) {
  page.setDefaultTimeout(6000)
  const checks = []
  const check = (result, label) => {
    if (!result) throw Error(label)
    checks.push(label)
  }
  const panel = page.locator('.pane:not([hidden]) .mongo-panel')
  const button = (parent, name) => parent.getByRole('button', { name, exact: true })
  const click = (name) => button(panel, name).click()
  const row = panel.locator('tbody tr').first()
  const shot = (name) => page.screenshot({ path: 'output/playwright/mongo-' + name + '.png' })
  await page.setViewportSize({ width: 1440, height: 900 })
  await button(page, 'MongoDB 文档演示').click()
  await panel.getByText('137', { exact: true }).waitFor()
  check((await row.innerText()).includes('KiB'), '集合数量和大小')
  await button(page.locator('aside'), 'shop').click()
  await page.locator('aside .leaf[title="orders"]').filter({ hasText: '137' }).click()
  await panel.locator('.mongo-doc').first().waitFor()
  check((await panel.locator('.mongo-doc').count()) === 50, '文档分页')
  await panel.locator('.mongo-doc').first().getByText('"customer"', { exact: true }).click()
  await panel.getByText('"杭州"', { exact: true }).first().waitFor()
  check((await panel.innerText()).includes('$oid'), '展开 JSON 嵌套字段')
  await shot('tree')
  for (const [from, to, theme] of [
    ['深海蓝', '曜石黑', 'ink'],
    ['曜石黑', '晴空白', 'light'],
    ['晴空白', '竹青绿', 'jade'],
    ['竹青绿', '深海蓝', 'dark'],
  ]) {
    await button(page, from).click()
    await button(page, to).click()
    check((await page.locator('html').getAttribute('data-theme')) === theme && (await panel.isVisible()), to)
  }
  await click('表格')
  await panel.getByTitle('下一页').click()
  await row.getByText('10051', { exact: true }).waitFor()
  check((await row.innerText()).includes('10051'), '表格下一页')
  await panel.getByLabel('过滤器').fill('[]')
  await click('查询')
  check((await panel.getByRole('alert').innerText()).includes('对象'), '过滤器校验')
  await panel.getByLabel('过滤器').fill('{"customer.city":"杭州"}')
  await panel.getByLabel('排序').fill('{"order_no":-1}')
  await panel.getByLabel('字段投影').fill('{"order_no":1,"_id":0}')
  await click('查询')
  await row.getByText('10136', { exact: true }).waitFor()
  check(
    (await panel.locator('tbody tr').count()) === 28 && (await row.locator('td').count()) === 2,
    '过滤、排序和投影',
  )
  await click('聚合')
  const pipe = panel.getByLabel(/聚合管道/)
  for (const stage of ['$out', '$merge']) {
    await pipe.fill(JSON.stringify([{ [stage]: 'demo' }]))
    await click('执行聚合')
    check((await panel.getByRole('alert').innerText()).includes('拦截'), stage + ' 拦截')
  }
  await pipe.fill('[{"$sort":{"order_no":1}},{"$limit":52}]')
  await click('执行聚合')
  await panel.getByTitle('下一页').click()
  await row.getByText('10051', { exact: true }).waitFor()
  check(
    (await panel.locator('tbody tr').count()) === 2 && (await panel.getByTitle('下一页').isDisabled()),
    '聚合末页',
  )
  await page.setViewportSize({ width: 940, height: 650 })
  check(
    await panel.evaluate(
      (el) => el.scrollWidth === el.clientWidth && el.getBoundingClientRect().bottom <= innerHeight,
    ),
    '紧凑窗口',
  )
  await shot('aggregate')
  await click('索引')
  await panel.getByText('order_no_1').waitFor()
  check((await panel.innerText()).includes('status_time'), '唯一与复合索引')
  await click('统计')
  await panel.getByText('137', { exact: true }).waitFor()
  check((await panel.innerText()).includes('索引大小'), '集合统计')
  await button(page.locator('aside'), 'analytics').click()
  await click('events')
  await click('索引')
  await panel.getByText('event_expiry').waitFor()
  check((await panel.innerText()).replaceAll(',', '').includes('86400'), '切库和 TTL 索引')
  await button(page.locator('.tabs'), '查询 1').click()
  check(await page.getByLabel('SQL 编辑器').isVisible(), '保留 SQL 标签')
  await button(page, '新建连接').click()
  const dialog = page.getByRole('dialog')
  await dialog.locator('.driver-options button').filter({ hasText: 'MongoDB' }).click()
  await dialog.getByLabel('连接名称').fill('临时文档库')
  await dialog.locator('summary').click()
  const marker = ['demo', 'only'].join('-')
  const uri = [
    'mongo',
    'db',
    ':',
    '/',
    '/',
    ['test', 'user'].join('_'),
    ':',
    marker,
    '@',
    'localhost',
    '/shop',
    '?authSource=admin&tls=true',
  ].join('')
  await dialog.getByLabel('MongoDB URI').fill(uri)
  await button(dialog, '解析 URI').click()
  check(
    (await dialog.getByLabel('端口').inputValue()) === '27017' &&
      (await dialog.getByLabel(/认证库/).inputValue()) === 'admin' &&
      (await dialog.getByRole('checkbox').isChecked()),
    '解析 URI',
  )
  await button(dialog, '测试连接').click()
  await dialog.getByText(/演示参数校验通过/).waitFor()
  await button(dialog, '保存连接').click()
  await dialog.waitFor({ state: 'hidden' })
  const stored = await page.evaluate(() => localStorage.getItem('qigo.demo.profiles.v1'))
  check(
    !stored.includes(marker) &&
      !stored.includes('password') &&
      !stored.includes('://') &&
      JSON.parse(stored).length === 7,
    '连接配置不含密码或 URI',
  )
  await button(page, '管理 临时文档库').click()
  await button(dialog, '删除连接').click()
  await button(dialog, '确认删除').click()
  await dialog.waitFor({ state: 'hidden' })
  return checks
}
