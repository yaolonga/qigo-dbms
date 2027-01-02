async function browserTransfer(page) {
  page.setDefaultTimeout(9000)
  const results = []
  const check = (ok, name) => {
    if (!ok) throw Error(name)
    results.push(name)
  }
  const dialog = page.getByRole('dialog')
  const button = (name) => page.getByRole('button', { name, exact: true })
  const click = (name) => button(name).click()
  const select = (name, value) => dialog.getByRole('combobox', { name, exact: true }).selectOption(value)
  const text = () => dialog.innerText()
  await page.setViewportSize({ width: 960, height: 640 })
  await page.locator('aside .leaf[title="orders"]').click()
  for (const [format, from, to] of [
    ['csv', '深海蓝', '曜石黑'],
    ['xlsx', '曜石黑', '晴空白'],
    ['json', '晴空白', '竹青绿'],
    ['sql', '竹青绿', '深海蓝'],
  ]) {
    await click('导入导出')
    await select('文件格式', format)
    check(
      (await dialog
        .getByRole('combobox', { name: '数据表', exact: true })
        .evaluate((el) => el.selectedOptions[0].text)) === 'orders',
      from + ' · 选中表',
    )
    if (format === 'sql') {
      await select('转储范围', 'all')
      check((await text()).includes('已选 8 张表'), '整库排除视图')
      await select('转储范围', 'some')
      await dialog.getByLabel('customers', { exact: true }).check()
      await dialog.getByLabel('每条 INSERT 行数').fill('3')
    }
    const limit = dialog.getByLabel('每表行数上限')
    await limit.fill('0')
    check(await button('下一步').isDisabled(), format + ' · 行数下限')
    await limit.fill('6')
    await click('下一步')
    await button('下载文件').waitFor()
    check((await dialog.locator('tbody tr').count()) === 5, format + ' · 预览 5 行')
    const event = page.waitForEvent('download')
    await click('下载文件')
    const download = await event
    const path = 'output/playwright/transfer.' + format
    await download.saveAs(path)
    check(download.suggestedFilename().endsWith('.' + format), format + ' · 下载')
    await button('完成').waitFor()
    check(
      (await text()).includes('超出上限') && (await text()).includes(format === 'sql' ? '12 行' : '6 行'),
      format + ' · 截断报告',
    )
    await click('完成')
    await click('导入导出')
    await click('导入数据')
    await select('文件格式', format)
    await button('选择文件并预览').waitFor()
    await dialog.locator('input[type=file]').setInputFiles(path)
    await button('完成').waitFor()
    check(
      (await text()).includes('预览完成') && (await dialog.locator('tbody tr').count()) === 5,
      format + ' · 重新读取下载文件',
    )
    if (format !== 'sql') {
      check(
        (await dialog.getByLabel('第 1 列映射').inputValue()) === 'id' && (await text()).includes('10150'),
        format + ' · ID 自动匹配',
      )
      await select('第 2 列映射', 'id')
      check((await text()).includes('目标列不能重复'), format + ' · 重复映射校验')
      await select('第 2 列映射', '')
      await select('遇到错误行', 'skip')
    } else {
      check((await text()).includes('已拦截') && !(await button('执行脚本').count()), '脚本预检不执行')
    }
    check(
      await dialog.evaluate(
        (d) => d.scrollWidth === d.clientWidth && d.getBoundingClientRect().bottom <= innerHeight,
      ),
      from + ' · 紧凑窗口',
    )
    await page.screenshot({ path: 'output/playwright/transfer-' + format + '.png' })
    await click('完成')
    await click(from)
    await click(to)
  }
  return results
}
