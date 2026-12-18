import { useEffect, useRef } from 'react'

const views = [[0, 1], [1, 2, 3], [1, 3, 4]] as const
const viewMasks = views.map(bandsInView => bandsInView.reduce<number>((mask, band) => mask | (1 << band), 0))
const bands = 5
const size = 14
const step = 22
const waveSpeed = 0.55 // pixels per millisecond
const waveWidth = 70
const invWaveWidth = 1 / waveWidth
const autoWaveMs = 3600
const pointerRadius = 90
const pointerRadiusSq = pointerRadius * pointerRadius
const invPointerRadius = 1 / pointerRadius
const levelSnap = 0.004
const maxWaves = 3
const tileClearPad = 3.2
const alphaSteps = 20
const alphaBucketCount = alphaSteps + 1
const alphaTable = Float32Array.from(
  { length: alphaBucketCount },
  (_, index) => (index === 0 ? 0.016 : index / alphaSteps),
)
const maxPointerCells = (Math.ceil((pointerRadius * 2) / step) + 2) ** 2

type Field = { left: number; top: number; right: number; bottom: number; cx: number; cy: number; rx: number; ry: number }
type Wave = { x: number; y: number; start: number; view: number; dist: Float32Array; maxDist: number }

function fieldFor(width: number, height: number, hero: DOMRect, content: DOMRect, canvas: DOMRect): Field {
  const heroLeft = hero.left - canvas.left
  const heroTop = hero.top - canvas.top
  if (width >= 1024 && width > height) {
    const left = heroLeft + hero.width * 0.48
    const right = Math.min(width, heroLeft + hero.width * 1.25)
    const cx = heroLeft + hero.width * 0.9
    return { left, top: heroTop, right, bottom: height, cx, cy: heroTop + (height - heroTop) * 0.5, rx: cx - left, ry: (height - heroTop) * 0.62 }
  }
  const top = Math.min(height - step * 4, content.bottom - canvas.top + 24)
  return { left: 0, top, right: width, bottom: height, cx: width / 2, cy: height, rx: width * 0.7, ry: height - top }
}

export function HeroTiles() {
  const canvasRef = useRef<HTMLCanvasElement>(null)
  useEffect(() => {
    const canvas = canvasRef.current
    const hero = canvas?.parentElement
    const content = hero?.querySelector('[data-hero-content]')
    const context = canvas?.getContext('2d')
    if (!canvas || !hero || !content || !context) return
    const pen: CanvasRenderingContext2D = context
    const animate = !window.matchMedia('(prefers-reduced-motion: reduce)').matches

    let count = 0
    let tileX = new Float32Array(0)
    let tileY = new Float32Array(0)
    let tileFade = new Float32Array(0)
    let tileBandBit = new Uint8Array(0)
    let tileView = new Uint8Array(0)
    let tileLevel = new Float32Array(0)
    let tileLift = new Float32Array(0)
    let drawnLift = new Float32Array(0)
    let drawnLevel = new Float32Array(0)
    let baseNext = new Int32Array(0)
    let sharedNext = new Int32Array(0)
    let dirtyList = new Int32Array(0)
    let dirtyMark = new Uint32Array(0)
    let dirtyStamp = 0

    let gridStartX = 0
    let gridStartY = 0
    let gridCols = 0
    let gridRows = 0
    let gridIndex = new Int32Array(0)

    const tileHead = new Int32Array(alphaBucketCount).fill(-1)
    const glowHead = new Int32Array(alphaBucketCount).fill(-1)
    const sharedHead = new Int32Array(alphaBucketCount).fill(-1)

    let pointerPrev = new Int32Array(maxPointerCells)
    let pointerCurr = new Int32Array(maxPointerCells)
    let pointerPrevCount = 0

    const waves: Wave[] = []
    const freeWaveBuffers: Float32Array[] = []
    const waveFronts = new Float32Array(maxWaves)

    let nextView = 1
    let pointerX = -999
    let pointerY = -999
    let hadPointerLift = false
    let pointerDirty = false
    let colors = { tile: '', shared: '', glow: '' }
    let field: Field | null = null
    let dpr = 1
    let fieldClearX = 0
    let fieldClearY = 0
    let fieldClearW = 0
    let fieldClearH = 0
    let canvasLeft = 0
    let canvasTop = 0
    let rectStale = false
    let canvasCleared = true
    let needsFullDraw = true
    let settling = false
    let inView = true
    let pageVisible = !document.hidden
    let paused = false
    let pausedAt = 0
    let frame = 0
    let autoTimer = 0
    let autoWaveDue = false
    let lastWave = -Infinity

    const readColors = () => {
      const style = getComputedStyle(hero)
      colors = {
        tile: style.getPropertyValue('--border-strong').trim(),
        shared: style.getPropertyValue('--success').trim(),
        glow: style.getPropertyValue('--muted-foreground').trim(),
      }
    }

    const syncRect = () => {
      if (!rectStale) return
      const box = canvas.getBoundingClientRect()
      canvasLeft = box.left
      canvasTop = box.top
      rectStale = false
    }

    const isNearField = (x: number, y: number) =>
      field !== null &&
      x >= field.left - pointerRadius &&
      x <= field.right + pointerRadius &&
      y >= field.top - pointerRadius &&
      y <= field.bottom + pointerRadius

    const fillWaveDistances = (dist: Float32Array, originX: number, originY: number) => {
      let maxDist = 0
      for (let i = 0; i < count; i++) {
        const dx = (tileX[i] ?? 0) - originX
        const dy = (tileY[i] ?? 0) - originY
        const d = Math.sqrt(dx * dx + dy * dy)
        dist[i] = d
        if (d > maxDist) maxDist = d
      }
      return maxDist
    }

    const scheduleAutoWave = (now: number) => {
      if (!animate || paused || !field || autoTimer !== 0) return
      const delay = Math.max(0, autoWaveMs - (now - lastWave))
      autoTimer = window.setTimeout(() => {
        autoTimer = 0
        if (paused) return
        autoWaveDue = true
        requestFrame()
      }, delay)
    }

    const requestFrame = () => {
      if (!animate || paused || frame !== 0) return
      if (autoTimer !== 0) {
        window.clearTimeout(autoTimer)
        autoTimer = 0
      }
      frame = requestAnimationFrame(onFrame)
    }

    const pause = () => {
      if (paused) return
      paused = true
      pausedAt = performance.now()
      autoWaveDue = false
      if (frame !== 0) {
        cancelAnimationFrame(frame)
        frame = 0
      }
      if (autoTimer !== 0) {
        window.clearTimeout(autoTimer)
        autoTimer = 0
      }
    }

    const resume = () => {
      if (!paused) return
      paused = false
      const now = performance.now()
      const pausedMs = Math.max(0, now - pausedAt)
      lastWave += pausedMs
      for (const wave of waves) wave.start += pausedMs
      rectStale = true
      if (needsFullDraw || waves.length > 0 || settling || pointerDirty) {
        requestFrame()
      } else {
        scheduleAutoWave(now)
      }
    }

    const syncPlayback = () => {
      if (!animate) return
      if (inView && pageVisible) resume()
      else pause()
    }

    const ripple = (x: number, y: number, time: number, schedule: boolean) => {
      if (count === 0) return
      let dist: Float32Array | undefined
      if (waves.length >= maxWaves) {
        dist = waves.shift()?.dist
      } else {
        dist = freeWaveBuffers.pop()
      }
      if (!dist || dist.length !== count) dist = new Float32Array(count)
      const maxDist = fillWaveDistances(dist, x, y)
      waves.push({ x, y, start: time, view: nextView, dist, maxDist })
      nextView = (nextView + 1) % views.length
      lastWave = time
      autoWaveDue = false
      if (schedule) requestFrame()
    }

    const applyPointerLift = (outIndices: Int32Array) => {
      if (!isNearField(pointerX, pointerY) || gridCols === 0 || gridRows === 0) return 0
      const minCol = Math.max(0, Math.floor((pointerX - pointerRadius - gridStartX) / step))
      const maxCol = Math.min(gridCols - 1, Math.ceil((pointerX + pointerRadius - gridStartX) / step))
      const minRow = Math.max(0, Math.floor((pointerY - pointerRadius - gridStartY) / step))
      const maxRow = Math.min(gridRows - 1, Math.ceil((pointerY + pointerRadius - gridStartY) / step))
      let hitCount = 0
      for (let row = minRow; row <= maxRow; row++) {
        const rowOffset = row * gridCols
        for (let col = minCol; col <= maxCol; col++) {
          const idx = gridIndex[rowOffset + col] ?? -1
          if (idx === -1) continue
          const dx = (tileX[idx] ?? 0) - pointerX
          const dy = (tileY[idx] ?? 0) - pointerY
          const d2 = dx * dx + dy * dy
          if (d2 >= pointerRadiusSq) continue
          tileLift[idx] = 1 - Math.sqrt(d2) * invPointerRadius
          outIndices[hitCount++] = idx
        }
      }
      return hitCount
    }

    const flushPass = (color: string, heads: Int32Array, nexts: Int32Array) => {
      pen.fillStyle = color
      for (let b = 0; b < alphaBucketCount; b++) {
        let i = heads[b] ?? -1
        if (i === -1) continue
        pen.globalAlpha = alphaTable[b] ?? 1
        while (i !== -1) {
          const lift = tileLift[i] ?? 0
          const grow = size * (1 + lift * 0.45)
          const inset = (size - grow) * 0.5
          pen.fillRect((tileX[i] ?? 0) + inset, (tileY[i] ?? 0) + inset, grow, grow)
          i = nexts[i] ?? -1
        }
        heads[b] = -1
      }
    }

    const paintTiles = (full: boolean, dirtyCount: number) => {
      if (count === 0) {
        needsFullDraw = false
        canvasCleared = false
        return
      }
      let usedPasses = 0

      const bucketTile = (i: number) => {
        const lift = tileLift[i] ?? 0
        const level = tileLevel[i] ?? 0
        const fade = tileFade[i] ?? 0
        drawnLift[i] = lift
        drawnLevel[i] = level

        let passes = 0
        const baseAlpha = fade * (0.5 + lift * 0.5)
        const baseBucket = Math.min(alphaSteps, Math.round(baseAlpha * alphaSteps))
        if (lift > 0.05) {
          baseNext[i] = glowHead[baseBucket] ?? -1
          glowHead[baseBucket] = i
          passes |= 2
        } else {
          baseNext[i] = tileHead[baseBucket] ?? -1
          tileHead[baseBucket] = i
          passes |= 1
        }

        if (level > 0.01) {
          const sharedAlpha = fade * level * (0.85 + lift * 0.15)
          if (sharedAlpha >= 0.008) {
            const sharedBucket = Math.min(alphaSteps, Math.round(sharedAlpha * alphaSteps))
            sharedNext[i] = sharedHead[sharedBucket] ?? -1
            sharedHead[sharedBucket] = i
            passes |= 4
          }
        }
        return passes
      }

      if (full || dpr < 1 || dirtyCount > count * 0.65) {
        if (!canvasCleared && fieldClearW > 0 && fieldClearH > 0) {
          pen.setTransform(1, 0, 0, 1, 0, 0)
          pen.clearRect(fieldClearX, fieldClearY, fieldClearW, fieldClearH)
          pen.setTransform(dpr, 0, 0, dpr, 0, 0)
        }
        for (let i = 0; i < count; i++) usedPasses |= bucketTile(i)
        needsFullDraw = false
      } else {
        if (dirtyCount === 0) return
        pen.setTransform(1, 0, 0, 1, 0, 0)
        const canvasW = canvas.width
        const canvasH = canvas.height
        for (let k = 0; k < dirtyCount; k++) {
          const i = dirtyList[k] ?? 0
          const x = tileX[i] ?? 0
          const y = tileY[i] ?? 0
          const px0 = Math.max(0, Math.floor((x - tileClearPad) * dpr))
          const py0 = Math.max(0, Math.floor((y - tileClearPad) * dpr))
          const px1 = Math.min(canvasW, Math.ceil((x + size + tileClearPad) * dpr))
          const py1 = Math.min(canvasH, Math.ceil((y + size + tileClearPad) * dpr))
          if (px1 > px0 && py1 > py0) pen.clearRect(px0, py0, px1 - px0, py1 - py0)
        }
        pen.setTransform(dpr, 0, 0, dpr, 0, 0)
        for (let k = 0; k < dirtyCount; k++) usedPasses |= bucketTile(dirtyList[k] ?? 0)
      }

      if ((usedPasses & 1) !== 0) flushPass(colors.tile, tileHead, baseNext)
      if ((usedPasses & 2) !== 0) flushPass(colors.glow, glowHead, baseNext)
      if ((usedPasses & 4) !== 0) flushPass(colors.shared, sharedHead, sharedNext)
      pen.globalAlpha = 1
      canvasCleared = false
    }

    function draw(time: number) {
      if (animate && field && (autoWaveDue || time - lastWave >= autoWaveMs)) {
        ripple(
          field.cx + (Math.random() - 0.5) * field.rx,
          field.cy + (Math.random() - 0.5) * field.ry,
          time,
          false,
        )
      }
      pointerDirty = false

      if (!animate) {
        paintTiles(true, count)
        return
      }

      const fullPass = needsFullDraw || waves.length > 0 || settling
      let dirtyCount = 0

      if (fullPass) {
        tileLift.fill(0)
        pointerPrevCount = applyPointerLift(pointerPrev)
        hadPointerLift = pointerPrevCount > 0

        const waveCount = waves.length
        for (let w = 0; w < waveCount; w++) {
          const wave = waves[w]
          if (wave) waveFronts[w] = Math.max(0, (time - wave.start) * waveSpeed)
        }

        let stillSettling = false
        for (let i = 0; i < count; i++) {
          let lift = tileLift[i] ?? 0
          let view = tileView[i] ?? 0
          for (let w = 0; w < waveCount; w++) {
            const wave = waves[w]
            if (!wave) continue
            const front = waveFronts[w] ?? 0
            const dist = wave.dist[i] ?? 0
            if (dist < front) view = wave.view
            const delta = Math.abs(dist - front)
            if (delta < waveWidth) {
              const waveLift = 1 - delta * invWaveWidth
              if (waveLift > lift) lift = waveLift
            }
          }
          tileView[i] = view
          tileLift[i] = lift

          const shared = ((viewMasks[view] ?? 0) & (tileBandBit[i] ?? 0)) !== 0 ? 1 : 0
          let level = tileLevel[i] ?? 0
          if (level !== shared) {
            level += (shared - level) * 0.08
            if (Math.abs(shared - level) < levelSnap) {
              level = shared
            } else {
              stillSettling = true
            }
            tileLevel[i] = level
          }

          if (!needsFullDraw && (lift !== (drawnLift[i] ?? 0) || level !== (drawnLevel[i] ?? 0))) {
            dirtyList[dirtyCount++] = i
          }
        }

        while (waves.length > 0) {
          const oldest = waves[0]
          if (!oldest || (time - oldest.start) * waveSpeed <= oldest.maxDist + waveWidth) break
          waves.shift()
          if (freeWaveBuffers.length < maxWaves) freeWaveBuffers.push(oldest.dist)
        }
        settling = stillSettling
        paintTiles(needsFullDraw, dirtyCount)
      } else {
        if (dirtyStamp === 0xffffffff) {
          dirtyMark.fill(0)
          dirtyStamp = 0
        }
        dirtyStamp += 1
        for (let k = 0; k < pointerPrevCount; k++) {
          tileLift[pointerPrev[k] ?? 0] = 0
        }
        const currCount = applyPointerLift(pointerCurr)
        const collectDirty = (indices: Int32Array, length: number) => {
          for (let k = 0; k < length; k++) {
            const i = indices[k] ?? 0
            if (dirtyMark[i] !== dirtyStamp) {
              dirtyMark[i] = dirtyStamp
              if ((tileLift[i] ?? 0) !== (drawnLift[i] ?? 0)) dirtyList[dirtyCount++] = i
            }
          }
        }
        collectDirty(pointerPrev, pointerPrevCount)
        collectDirty(pointerCurr, currCount)
        const swap = pointerPrev
        pointerPrev = pointerCurr
        pointerCurr = swap
        pointerPrevCount = currCount
        hadPointerLift = currCount > 0
        paintTiles(false, dirtyCount)
      }

      if (!paused) {
        if (waves.length > 0 || settling) {
          requestFrame()
        } else {
          scheduleAutoWave(time)
        }
      }
    }

    function onFrame(time: number) {
      frame = 0
      draw(time)
    }

    const layout = () => {
      const box = canvas.getBoundingClientRect()
      canvasLeft = box.left
      canvasTop = box.top
      rectStale = false
      dpr = Math.min(window.devicePixelRatio || 1, 1.5)
      canvas.width = Math.round(box.width * dpr)
      canvas.height = Math.round(box.height * dpr)
      pen.setTransform(dpr, 0, 0, dpr, 0, 0)
      canvasCleared = true
      needsFullDraw = true
      settling = false
      pointerPrevCount = 0
      hadPointerLift = false

      if (box.width <= 0 || box.height <= 0) {
        field = null
        count = 0
        gridCols = 0
        gridRows = 0
        fieldClearW = 0
        fieldClearH = 0
        waves.length = 0
        return box
      }

      field = fieldFor(box.width, box.height, hero.getBoundingClientRect(), content.getBoundingClientRect(), box)
      const { left, top, right, bottom, cx, cy, rx, ry } = field
      gridStartX = Math.ceil(left / step) * step
      gridStartY = Math.ceil(top / step) * step
      gridCols = right > gridStartX ? Math.ceil((right - gridStartX) / step) : 0
      gridRows = bottom > gridStartY ? Math.ceil((bottom - gridStartY) / step) : 0
      const gridTotal = gridCols * gridRows
      gridIndex = new Int32Array(gridTotal).fill(-1)

      const xs: number[] = []
      const ys: number[] = []
      const fades: number[] = []
      const bandBits: number[] = []
      const spanX = right - left
      if (rx > 0 && ry > 0 && spanX > 0 && gridCols > 0 && gridRows > 0) {
        for (let row = 0; row < gridRows; row++) {
          const y = gridStartY + row * step
          const rowOffset = row * gridCols
          for (let col = 0; col < gridCols; col++) {
            const x = gridStartX + col * step
            const fade = Math.max(0, Math.min(1, (1 - Math.hypot((x - cx) / rx, (y - cy) / ry)) / 0.55))
            if (fade < 0.03) continue
            const band = Math.min(bands - 1, Math.floor(((x - left) / spanX) * bands))
            gridIndex[rowOffset + col] = xs.length
            xs.push(x)
            ys.push(y)
            fades.push(fade)
            bandBits.push(1 << band)
          }
        }
      }

      count = xs.length
      tileX = new Float32Array(count)
      tileY = new Float32Array(count)
      tileFade = new Float32Array(count)
      tileBandBit = new Uint8Array(count)
      tileView = new Uint8Array(count)
      tileLevel = new Float32Array(count)
      tileLift = new Float32Array(count)
      drawnLift = new Float32Array(count)
      drawnLevel = new Float32Array(count)
      baseNext = new Int32Array(count)
      sharedNext = new Int32Array(count)
      dirtyList = new Int32Array(count)
      dirtyMark = new Uint32Array(count)
      dirtyStamp = 0

      const initialMask = viewMasks[0] ?? 0
      let minX = Infinity
      let minY = Infinity
      let maxX = -Infinity
      let maxY = -Infinity
      for (let i = 0; i < count; i++) {
        const x = xs[i] ?? 0
        const y = ys[i] ?? 0
        const bandBit = bandBits[i] ?? 0
        tileX[i] = x
        tileY[i] = y
        tileFade[i] = fades[i] ?? 0
        tileBandBit[i] = bandBit
        tileLevel[i] = (initialMask & bandBit) !== 0 ? 1 : 0
        if (x < minX) minX = x
        if (y < minY) minY = y
        if (x > maxX) maxX = x
        if (y > maxY) maxY = y
      }

      if (count > 0) {
        fieldClearX = Math.max(0, Math.floor((minX - tileClearPad) * dpr))
        fieldClearY = Math.max(0, Math.floor((minY - tileClearPad) * dpr))
        fieldClearW = Math.max(0, Math.min(canvas.width, Math.ceil((maxX + size + tileClearPad) * dpr)) - fieldClearX)
        fieldClearH = Math.max(0, Math.min(canvas.height, Math.ceil((maxY + size + tileClearPad) * dpr)) - fieldClearY)
      } else {
        fieldClearW = 0
        fieldClearH = 0
      }

      freeWaveBuffers.length = 0
      for (const wave of waves) {
        if (wave.dist.length !== count) wave.dist = new Float32Array(count)
        wave.maxDist = fillWaveDistances(wave.dist, wave.x, wave.y)
      }

      readColors()
      if (!animate) {
        draw(0)
      } else if (!paused) {
        requestFrame()
      }
      return box
    }

    const markRectStale = () => { rectStale = true }

    const move = (event: PointerEvent) => {
      syncRect()
      pointerX = event.clientX - canvasLeft
      pointerY = event.clientY - canvasTop
      if (isNearField(pointerX, pointerY) || hadPointerLift) {
        pointerDirty = true
        requestFrame()
      }
    }

    const leave = () => {
      pointerX = -999
      pointerY = -999
      if (hadPointerLift) {
        pointerDirty = true
        requestFrame()
      }
    }

    const press = (event: PointerEvent) => {
      if (!animate || (event.target instanceof Element && event.target.closest('a, button'))) return
      syncRect()
      ripple(event.clientX - canvasLeft, event.clientY - canvasTop, performance.now(), true)
    }

    const onVisibility = () => {
      pageVisible = !document.hidden
      syncPlayback()
    }

    const resize = new ResizeObserver(layout)
    resize.observe(canvas)
    resize.observe(content)
    const theme = new MutationObserver(() => {
      readColors()
      needsFullDraw = true
      if (!animate) draw(0)
      else if (!paused) requestFrame()
    })
    theme.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] })

    let intersection: IntersectionObserver | null = null
    if (animate) {
      intersection = new IntersectionObserver(entries => {
        const entry = entries[entries.length - 1]
        if (!entry) return
        inView = entry.isIntersecting
        syncPlayback()
      })
      intersection.observe(canvas)
      document.addEventListener('visibilitychange', onVisibility)
      window.addEventListener('scroll', markRectStale, { passive: true, capture: true })
      window.addEventListener('resize', markRectStale, { passive: true })
      hero.addEventListener('pointermove', move)
      hero.addEventListener('pointerleave', leave)
      hero.addEventListener('pointerdown', press)
    }

    paused = animate
    const initialBox = layout()
    if (animate) {
      inView = initialBox.bottom > 0 && initialBox.top < window.innerHeight
      pageVisible = !document.hidden
      const now = performance.now()
      lastWave = now - autoWaveMs + 1000
      if (inView && pageVisible) {
        paused = false
        requestFrame()
      } else {
        pausedAt = now
      }
    }

    return () => {
      cancelAnimationFrame(frame)
      window.clearTimeout(autoTimer)
      resize.disconnect()
      theme.disconnect()
      intersection?.disconnect()
      if (animate) {
        document.removeEventListener('visibilitychange', onVisibility)
        window.removeEventListener('scroll', markRectStale, { capture: true })
        window.removeEventListener('resize', markRectStale)
        hero.removeEventListener('pointermove', move)
        hero.removeEventListener('pointerleave', leave)
        hero.removeEventListener('pointerdown', press)
      }
    }
  }, [])
  return <canvas aria-hidden className="landing-tiles" ref={canvasRef} />
}
