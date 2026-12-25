import { defineHandler } from 'nitro/h3'

export default defineHandler(({ res }) => {
  res.status = 404
  res.headers.set('content-type', 'text/plain; charset=utf-8')
  return 'Not found\n'
})
