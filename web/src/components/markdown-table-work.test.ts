import assert from 'node:assert/strict'
import { Session, type Profiler } from 'node:inspector'
import test from 'node:test'

test('four times the table rows take about four times the work to show', async () => {
  const session = new Session()
  session.connect()
  session.post('Profiler.enable')
  session.post('Profiler.startPreciseCoverage', { callCount: true, detailed: true })
  const { createElement } = await import('react')
  const { renderToStaticMarkup } = await import('react-dom/server')
  const { default: Markdown } = await import('react-markdown')
  const { default: remarkGfm } = await import('remark-gfm')

  const stepsToShow = (rows: number) => {
    const table = '|a|b|c|d|\n|-|-|-|-|\n' + '|1|2|3|4|\n'.repeat(rows)
    session.post('Profiler.takePreciseCoverage')
    const page = renderToStaticMarkup(createElement(Markdown, { remarkPlugins: [remarkGfm] }, table))
    assert.equal(page.split('<td>').length - 1, rows * 4)
    let steps = 0
    session.post('Profiler.takePreciseCoverage', (error: Error | null, { result }: Profiler.TakePreciseCoverageReturnType) => {
      assert.equal(error, null)
      for (const script of result) {
        for (const { ranges } of script.functions) {
          for (const { count } of ranges) steps += count
        }
      }
    })
    return steps
  }

  stepsToShow(1)
  const small = stepsToShow(100)
  const large = stepsToShow(400)
  session.disconnect()
  assert.ok(large < small * 5, `${small} steps for 100 rows, ${large} for 400`)
})
