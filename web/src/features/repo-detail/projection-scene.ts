import {
  BoxGeometry, BufferAttribute, BufferGeometry, CanvasTexture, Color, ConeGeometry, DirectionalLight, DoubleSide,
  Float32BufferAttribute, Group, HemisphereLight, InstancedMesh, Line, LineBasicMaterial, LineSegments, Matrix4, Mesh,
  MeshBasicMaterial, MeshPhongMaterial, PerspectiveCamera, PlaneGeometry, QuadraticBezierCurve3, Quaternion, Scene, Shape,
  ShapeGeometry, SRGBColorSpace, TubeGeometry, Vector3, WebGLRenderer, type Material, type MeshBasicMaterialParameters,
} from 'three'

export type ProjectionPhase = 'repo' | 'public' | 'request' | 'merged'
export type ProjectionScene = { jump(time: number): void; setPlaying(playing: boolean): void; refresh(): void; dispose(): void }
type Options = { label: string; onPhase: (phase: ProjectionPhase) => void }
type Pin = 'repo' | 'priv' | 'view' | 'req'
const PINS = ['repo', 'priv', 'view', 'req'] as const

const LOOP = 10
const STATIC_TIME = 6.2
const N = 4, GAP = 0.94, SIZE = 0.76, REPO_Y = 1.68, VIEW_Y = -1.78
const OFF = (N - 1) / 2
const TRAY_W = N * GAP + 0.44
type Slot = { x: number; z: number; pub: boolean; h: number; order: number }
const slot = ([ix, iz, pub, h]: readonly [number, number, boolean, number]): Slot =>
  ({ x: (ix - OFF) * GAP, z: (iz - OFF) * GAP, pub, h, order: (ix + iz) / 6 })
const reqSlot = slot([3, 2, true, 0.62])
const LAYOUT = [
  ...([
    [0, 0, true, 0.62], [1, 0, true, 0.5], [2, 0, false, 0.46], [3, 0, false, 0.46],
    [0, 1, true, 0.52], [1, 1, false, 0.46], [2, 1, false, 0.46], [3, 1, true, 0.6],
    [0, 2, false, 0.46], [1, 2, true, 0.68], [2, 2, true, 0.56],
    [0, 3, false, 0.46], [1, 3, false, 0.46], [2, 3, true, 0.52], [3, 3, true, 0.58],
  ] as const).map(slot),
  reqSlot,
]
const privs = LAYOUT.filter(b => !b.pub)
const pubsOther = LAYOUT.filter(b => b.pub && b !== reqSlot)
const allPubs = LAYOUT.filter(b => b.pub)

const clamp = (v: number) => Math.min(1, Math.max(0, v))
const ss = (a: number, b: number, t: number) => { const x = clamp((t - a) / (b - a)); return x * x * (3 - 2 * x) }
const easeOut = (x: number) => 1 - Math.pow(1 - x, 3)
const easeInOut = (x: number) => x < 0.5 ? 4 * x * x * x : 1 - Math.pow(-2 * x + 2, 3) / 2
const lerp = (a: number, b: number, t: number) => a + (b - a) * t

function phaseAt(t: number): ProjectionPhase {
  return t < 2.2 || t >= 9.85 ? 'repo' : t < 4.8 ? 'public' : t < 7.08 ? 'request' : 'merged'
}

function reducedMotion() {
  return matchMedia('(prefers-reduced-motion: reduce)').matches
    || (document.documentElement.dataset.appearance ?? '').split(' ').includes('reduced')
}

function roundedBox(w: number, h: number, d: number, r: number) {
  const g = new BoxGeometry(w, h, d, 5, 5, 5)
  const pos = g.getAttribute('position'), nor = g.getAttribute('normal')
  const half = [w / 2, h / 2, d / 2] as const
  const inner = [Math.max(0, half[0] - r), Math.max(0, half[1] - r), Math.max(0, half[2] - r)] as const
  const remap = (val: number, axis: 0 | 1 | 2) => {
    const a = Math.abs(val), s = Math.sign(val), t = a / half[axis]
    if (a <= 1e-5) return 0
    if (t >= 0.999) return s * half[axis]
    if (t >= 0.59) return s * (inner[axis] + r * 0.55)
    return t >= 0.19 ? s * inner[axis] : val
  }
  const v = new Vector3(), c = new Vector3(), dir = new Vector3()
  for (let i = 0; i < pos.count; i++) {
    v.set(remap(pos.getX(i), 0), remap(pos.getY(i), 1), remap(pos.getZ(i), 2))
    c.set(Math.max(-inner[0], Math.min(inner[0], v.x)), Math.max(-inner[1], Math.min(inner[1], v.y)), Math.max(-inner[2], Math.min(inner[2], v.z)))
    const len = dir.subVectors(v, c).length()
    if (len <= 1e-5) continue
    dir.divideScalar(len)
    v.copy(c).addScaledVector(dir, r)
    pos.setXYZ(i, v.x, v.y, v.z)
    nor.setXYZ(i, dir.x, dir.y, dir.z)
  }
  return g
}

function roundedRect(w: number, d: number, r: number) {
  const hw = w / 2, hd = d / 2, s = new Shape()
  s.moveTo(-hw + r, -hd)
  s.lineTo(hw - r, -hd); s.quadraticCurveTo(hw, -hd, hw, -hd + r)
  s.lineTo(hw, hd - r); s.quadraticCurveTo(hw, hd, hw - r, hd)
  s.lineTo(-hw + r, hd); s.quadraticCurveTo(-hw, hd, -hw, hd - r)
  s.lineTo(-hw, -hd + r); s.quadraticCurveTo(-hw, -hd, -hw + r, -hd)
  return s
}

function flat(shape: Shape, segments: number) {
  return new ShapeGeometry(shape, segments).rotateX(-Math.PI / 2)
}

function roundedOutline(w: number, d: number, r: number) {
  const hw = w / 2 - r, hd = d / 2 - r, first = new Vector3(w / 2, 0, hd), points = [first]
  for (const [cx, cz, a0] of [[hw, hd, 0], [-hw, hd, 0.5], [-hw, -hd, 1], [hw, -hd, 1.5]] as const) {
    for (let i = a0 === 0 ? 1 : 0; i <= 5; i++) {
      const a = (a0 + 0.5 * i / 5) * Math.PI
      points.push(new Vector3(cx + Math.cos(a) * r, 0, cz + Math.sin(a) * r))
    }
  }
  return new BufferGeometry().setFromPoints([...points, first.clone()])
}

function shadowTexture() {
  const canvas = document.createElement('canvas')
  canvas.width = canvas.height = 128
  const ctx = canvas.getContext('2d')
  for (let i = 0; ctx && i < 6; i++) {
    const pad = 12 + i * 5
    ctx.fillStyle = `rgba(0,0,0,${0.035 + i * 0.012})`
    ctx.beginPath()
    ctx.roundRect(pad, pad, 128 - pad * 2, 128 - pad * 2, 20 - i * 1.5)
    ctx.fill()
  }
  return new CanvasTexture(canvas)
}

export function mountProjection(stage: HTMLElement, options: Options): ProjectionScene {
  const renderer = new WebGLRenderer({ antialias: true, alpha: true, powerPreference: 'low-power' })
  try {
    return buildProjection(stage, renderer, options)
  } catch (error) {
    renderer.dispose()
    renderer.forceContextLoss()
    renderer.domElement.remove()
    throw error
  }
}

function buildProjection(stage: HTMLElement, renderer: WebGLRenderer, { label, onPhase }: Options): ProjectionScene {
  renderer.setPixelRatio(Math.min(devicePixelRatio || 1, 1.5))
  renderer.outputColorSpace = SRGBColorSpace
  const canvas = renderer.domElement
  canvas.setAttribute('role', 'img')
  canvas.setAttribute('aria-label', label)
  stage.prepend(canvas)
  const pins = Object.fromEntries(PINS.map(key => [key, stage.querySelector<HTMLElement>(`[data-pin="${key}"]`)])) as Record<Pin, HTMLElement | null>
  pins.repo?.classList.add('on')

  const scene = new Scene()
  const camera = new PerspectiveCamera(28, 1, 0.1, 80)
  scene.add(new HemisphereLight(0xffffff, 0x8a8f86, 1.45))
  const key = new DirectionalLight(0xffffff, 1.55)
  key.position.set(6, 12, 7)
  const fill = new DirectionalLight(0xffffff, 0.55)
  fill.position.set(-7, 5, -5)
  const world = new Group()
  scene.add(key, fill, world)

  const unit = roundedBox(SIZE, 1, SIZE, 0.1)
  const phong = (shininess: number) => new MeshPhongMaterial({ shininess })
  const basic = (opacity: number, extra: MeshBasicMaterialParameters = {}) => new MeshBasicMaterial({ transparent: true, opacity, depthWrite: false, ...extra })
  const line = (opacity: number) => new LineBasicMaterial({ transparent: true, opacity })
  const plate = flat(roundedRect(TRAY_W, TRAY_W, 0.24), 6)
  const outline = roundedOutline(TRAY_W, TRAY_W, 0.24)
  const shadow = shadowTexture()
  const add = <T extends Mesh | Line | LineSegments>(object: T, y?: number) => {
    if (y !== undefined) object.position.y = y
    world.add(object)
    return object
  }
  const shadowPlane = (material: MeshBasicMaterial, y: number) => {
    const mesh = add(new Mesh(new PlaneGeometry(TRAY_W + 1.15, TRAY_W + 1.15), material), y)
    mesh.rotation.x = -Math.PI / 2
  }

  const repoShadowMat = basic(0.55, { map: shadow })
  shadowPlane(repoShadowMat, REPO_Y - 0.12)
  const repoPlateMat = basic(0.68)
  add(new Mesh(plate, repoPlateMat), REPO_Y - 0.05)
  const repoFrameMat = line(0.72)
  add(new Line(outline, repoFrameMat), REPO_Y - 0.04)

  const m4 = new Matrix4(), q = new Quaternion(), p = new Vector3(), s = new Vector3(), col = new Color()
  const privMat = phong(10)
  const privMesh = add(new InstancedMesh(unit, privMat, privs.length))
  privs.forEach((b, i) => privMesh.setMatrixAt(i, m4.compose(p.set(b.x, REPO_Y + b.h / 2, b.z), q, s.set(1, b.h, 1))))
  const pubRepoMat = phong(24)
  const pubRepoMesh = add(new InstancedMesh(unit, pubRepoMat, pubsOther.length))
  const reqRepoMat = phong(26)
  const reqRepoBlock = add(new Mesh(unit, reqRepoMat))

  const viewShadowMat = basic(0, { map: shadow })
  shadowPlane(viewShadowMat, VIEW_Y - 0.12)
  const viewPlateMat = basic(0)
  add(new Mesh(plate, viewPlateMat), VIEW_Y - 0.05)
  const viewFrameMat = line(0.2)
  add(new Line(outline, viewFrameMat), VIEW_Y - 0.04)
  const hs = SIZE * 0.43, arm = 0.14, y0 = VIEW_Y - 0.03
  const corners = [[-1, -1], [1, -1], [1, 1], [-1, 1]] as const
  const brackets = privs.flatMap(({ x, z }) => corners.flatMap(([sx, sz]) => {
    const cx = x + sx * hs, cz = z + sz * hs
    return [cx, y0, cz, cx - sx * arm, y0, cz, cx, y0, cz, cx, y0, cz - sz * arm]
  }))
  const emptySlotsMat = line(0)
  add(new LineSegments(new BufferGeometry().setAttribute('position', new Float32BufferAttribute(brackets, 3)), emptySlotsMat))

  const pubViewMat = phong(24)
  const pubViewMesh = add(new InstancedMesh(unit, pubViewMat, pubsOther.length))
  const reqViewMat = phong(28)
  const reqViewBlock = add(new Mesh(unit, reqViewMat))

  const beamsMat = line(0)
  const beams = add(new LineSegments(new BufferGeometry().setAttribute('position', new BufferAttribute(
    new Float32Array(allPubs.flatMap(b => [b.x, REPO_Y - 0.02, b.z, b.x, VIEW_Y + b.h, b.z])), 3)), beamsMat))

  const arcCurve = new QuadraticBezierCurve3(
    new Vector3(reqSlot.x, VIEW_Y + reqSlot.h / 2, reqSlot.z),
    new Vector3(reqSlot.x + 2.35, (REPO_Y + VIEW_Y) * 0.5 + 0.1, reqSlot.z + 0.58),
    new Vector3(reqSlot.x, REPO_Y + reqSlot.h / 2, reqSlot.z),
  )
  const ARC_SEGS = 28, ARC_RAD = 6
  const arcGuideMat = basic(0)
  const arcGuide = add(new Mesh(new TubeGeometry(arcCurve, ARC_SEGS, 0.018, ARC_RAD, false), arcGuideMat))
  const arcGeo = new TubeGeometry(arcCurve, ARC_SEGS, 0.036, ARC_RAD, false)
  const arcMat = new MeshBasicMaterial({ transparent: true, opacity: 0 })
  const arcMesh = add(new Mesh(arcGeo, arcMat))
  const arrowMat = new MeshBasicMaterial({ transparent: true, opacity: 0 })
  const arrow = add(new Mesh(new ConeGeometry(0.11, 0.24, 8), arrowMat))
  arrow.position.copy(arcCurve.getPoint(0.87))
  arrow.quaternion.setFromUnitVectors(new Vector3(0, 1, 0), arcCurve.getTangent(0.87).normalize())
  const reqTravelMat = phong(30)
  const reqTravel = add(new Mesh(unit, reqTravelMat))
  const collar = flat((() => {
    const outer = roundedRect(SIZE + 0.188, SIZE + 0.188, 0.164)
    outer.holes.push(roundedRect(SIZE + 0.092, SIZE + 0.092, 0.116))
    return outer
  })(), 5)
  const ring = (material: MeshBasicMaterial) => {
    const mesh = add(new Mesh(collar, material))
    mesh.position.set(reqSlot.x, REPO_Y + reqSlot.h + 0.04, reqSlot.z)
    return mesh
  }
  const targetRingMat = basic(0, { side: DoubleSide })
  const targetRing = ring(targetRingMat)
  const mergeGlowMat = basic(0, { side: DoubleSide })
  const mergeGlow = ring(mergeGlowMat)
  const mergeRingMat = basic(0, { side: DoubleSide })
  const mergeRing = ring(mergeRingMat)

  const anchors: Record<Pin, Vector3> = {
    repo: new Vector3(-2.3, REPO_Y + 0.72, -0.78),
    priv: new Vector3(-2.12, REPO_Y + 0.18, 1.58),
    view: new Vector3(-2.3, VIEW_Y + 0.42, -0.5),
    req: new Vector3(),
  }

  const palette = { accent: new Color(), view: new Color(), private: new Color(), tray: new Color(), line: new Color(), request: new Color() }
  const probe = document.createElement('span')
  probe.hidden = true
  stage.append(probe)
  const pixelCanvas = document.createElement('canvas')
  pixelCanvas.width = pixelCanvas.height = 1
  const pixel = pixelCanvas.getContext('2d', { willReadFrequently: true })
  let dark = false
  let reduced = reducedMotion()
  function readPalette() {
    for (const name of ['accent', 'private', 'tray', 'line', 'request'] as const) {
      probe.style.color = `var(--projection-${name})`
      if (!pixel) continue
      pixel.clearRect(0, 0, 1, 1)
      pixel.fillStyle = getComputedStyle(probe).color
      pixel.fillRect(0, 0, 1, 1)
      const [r = 0, g = 0, b = 0] = pixel.getImageData(0, 0, 1, 1).data
      palette[name].setRGB(r / 255, g / 255, b / 255, SRGBColorSpace)
    }
    dark = document.documentElement.classList.contains('dark')
    palette.view.copy(palette.accent).lerp(new Color(0xffffff), dark ? 0.06 : 0.1)
    privMat.color.copy(palette.private)
    pubRepoMat.color.copy(palette.accent)
    pubViewMat.color.copy(palette.view)
    repoPlateMat.color.copy(palette.tray)
    repoFrameMat.color.copy(palette.line)
    emptySlotsMat.color.copy(palette.line)
    for (const m of [viewPlateMat, viewFrameMat, beamsMat, mergeGlowMat, mergeRingMat]) m.color.copy(palette.accent)
    for (const m of [arcGuideMat, targetRingMat]) m.color.copy(palette.request)
    for (const m of [privMat, pubRepoMat, reqRepoMat, pubViewMat, reqViewMat, reqTravelMat]) m.specular.setHex(dark ? 0x3b4440 : 0x2a302d)
    repoShadowMat.opacity = dark ? 0.45 : 0.62
  }
  readPalette()

  let lastLift = -1, lastViewKey = '', activePhase: ProjectionPhase | '' = ''
  function frameAt(t: number) {
    const reset = ss(8.85, 9.85, t)
    const lift = ss(1.25, 2, t) * (1 - ss(2.35, 3, t)) * 0.1
    if (Math.abs(lift - lastLift) > 1e-4) {
      lastLift = lift
      pubsOther.forEach((b, i) => pubRepoMesh.setMatrixAt(i, m4.compose(p.set(b.x, REPO_Y + b.h / 2 + lift, b.z), q, s.set(1, b.h, 1))))
      pubRepoMesh.instanceMatrix.needsUpdate = true
    }

    const viewOpen = ss(2.2, 3.2, t) * (1 - reset)
    viewShadowMat.opacity = (dark ? 0.42 : 0.56) * viewOpen
    viewPlateMat.opacity = (dark ? 0.08 : 0.06) * viewOpen
    viewFrameMat.opacity = 0.18 + 0.58 * viewOpen
    emptySlotsMat.opacity = (dark ? 0.46 : 0.58) * viewOpen
    beamsMat.opacity = (dark ? 0.46 : 0.54) * ss(2.2, 2.65, t) * (1 - ss(4.55, 5.1, t)) * (1 - reset)
    beams.visible = beamsMat.opacity > 0.005

    const viewActive = t >= 2.15 && t < 9.88
    pubViewMesh.visible = reqViewBlock.visible = viewActive
    const fade = 1 - easeInOut(reset)
    const dropped = (b: Slot) => {
      const d0 = 2.2 + b.order * 0.45
      return { drop: easeOut(ss(d0, d0 + 0.85, t)), size: clamp(ss(d0, d0 + 0.25, t)) * fade }
    }
    const viewKey = t >= 3.65 && t <= 8.85 ? 'settled' : t.toFixed(3)
    if (viewActive && viewKey !== lastViewKey) {
      lastViewKey = viewKey
      pubsOther.forEach((b, i) => {
        const { drop, size } = dropped(b)
        p.set(b.x, lerp(REPO_Y + b.h / 2, VIEW_Y + b.h / 2, drop) + reset * 0.45, b.z)
        pubViewMesh.setMatrixAt(i, m4.compose(p, q, s.set(Math.max(0.001, size), Math.max(0.001, b.h * size), Math.max(0.001, size))))
      })
      pubViewMesh.instanceMatrix.needsUpdate = true
    }
    if (viewActive) {
      const { drop, size } = dropped(reqSlot)
      const editOn = ss(4.8, 5.25, t) * (1 - ss(7.2, 7.7, t))
      const editPop = ss(4.85, 5.15, t) * (1 - ss(5.4, 5.8, t)) * 0.14
      reqViewBlock.position.set(reqSlot.x, lerp(REPO_Y + reqSlot.h / 2, VIEW_Y + reqSlot.h / 2, drop) + editPop + reset * 0.45, reqSlot.z)
      const k = Math.max(0.001, size * (1 + editPop * 0.25))
      reqViewBlock.scale.set(k, Math.max(0.001, reqSlot.h * k), k)
      reqViewMat.color.copy(palette.view).lerp(palette.request, editOn)
      reqViewMat.emissive.copy(palette.request)
      reqViewMat.emissiveIntensity = editOn * 0.18
    }

    const travel = easeInOut(ss(5.35, 7.05, t))
    const waiting = ss(4.95, 5.4, t) * (1 - ss(7.05, 7.22, t))
    const arriving = ss(6.55, 7.05, t) * (1 - ss(7.05, 7.22, t))
    const mergedHold = ss(7.05, 7.22, t) * (1 - ss(8.35, 8.85, t))
    const mergePop = ss(7.05, 7.25, t) * (1 - ss(7.25, 8.2, t))
    reqRepoBlock.visible = !(t > 6.85 && t < 7.12) || ss(6.85, 7.05, t) < 0.95
    const repoScale = Math.max(0.001, lerp(1, 0.86, arriving) + mergePop * 0.06)
    reqRepoBlock.position.set(reqSlot.x, REPO_Y + reqSlot.h / 2 + lift - waiting * 0.06 + mergePop * 0.09, reqSlot.z)
    reqRepoBlock.scale.set(repoScale, reqSlot.h * repoScale, repoScale)
    reqRepoMat.color.copy(palette.accent).lerp(palette.request, waiting * 0.22).lerp(palette.accent, mergedHold * 0.35)
    reqRepoMat.emissive.copy(waiting > mergedHold ? palette.request : palette.accent)
    reqRepoMat.emissiveIntensity = waiting * 0.1 + mergedHold * 0.28

    const targetOn = ss(4.95, 5.35, t) * (1 - ss(7, 7.22, t))
    targetRing.visible = targetOn > 0.005
    targetRingMat.opacity = 0.92 * targetOn
    targetRing.position.y = REPO_Y + reqSlot.h + 0.05 - waiting * 0.06
    targetRing.scale.setScalar(1 + Math.sin(t * 6.5) * 0.035 * targetOn)

    const guideOn = ss(5.05, 5.4, t) * (1 - ss(7.2, 7.8, t))
    arcGuide.visible = guideOn > 0.005
    arcGuideMat.opacity = 0.26 * guideOn
    const arcFade = 1 - ss(7.55, 8.35, t)
    arcMesh.visible = t > 5.1 && arcFade > 0.005
    const toMerged = (a: number, b: number) => col.copy(palette.request).lerp(palette.accent, ss(a, b, t))
    if (arcMesh.visible) {
      arcGeo.setDrawRange(0, Math.max(1, Math.floor(ss(5.15, 6.45, t) * ARC_SEGS)) * ARC_RAD * 6)
      arcMat.color.copy(toMerged(7.05, 7.4))
      arcMat.opacity = (dark ? 0.9 : 0.85) * arcFade
    }
    const arrowOn = ss(5.7, 6.15, t) * (1 - ss(7.1, 7.55, t))
    arrow.visible = arrowOn > 0.005
    arrowMat.color.copy(toMerged(7.05, 7.35))
    arrowMat.opacity = 0.92 * arrowOn

    reqTravel.visible = t > 5.3 && t < 7.18
    if (reqTravel.visible) {
      arcCurve.getPoint(travel, reqTravel.position)
      const k = Math.max(0.001, ss(5.3, 5.6, t) * (1 - ss(7.06, 7.18, t)))
      reqTravel.scale.set(k, reqSlot.h * k, k)
      const bank = Math.sin(Math.PI * travel)
      reqTravel.rotation.set(0, bank * 0.22, -bank * 0.16)
      reqTravelMat.color.copy(toMerged(6.95, 7.16))
      reqTravelMat.emissive.copy(reqTravelMat.color)
      reqTravelMat.emissiveIntensity = 0.22
    }

    mergeGlow.visible = mergedHold > 0.005
    mergeGlow.position.y = REPO_Y + reqSlot.h + 0.06 + mergePop * 0.09
    mergeGlowMat.opacity = 0.88 * mergedHold
    const ripple = ss(7.05, 8.1, t)
    mergeRing.visible = t > 7.04 && t < 8.12
    const rScale = lerp(1, 1.9, easeOut(ripple))
    mergeRing.scale.set(rScale, 1, rScale)
    mergeRingMat.opacity = (1 - ripple) * 0.82

    const phase = phaseAt(t)
    if (phase !== activePhase) {
      activePhase = phase
      onPhase(phase)
    }
    const merged = t >= 7.08
    pins.repo?.classList.toggle('hi', phase === 'repo' || phase === 'merged')
    pins.priv?.classList.toggle('on', t < 8.85)
    pins.view?.classList.toggle('on', t >= 2.45 && t < 9.1)
    pins.req?.classList.toggle('on', t >= 4.9 && t < 8.85)
    pins.req?.classList.toggle('merged', merged)
    if (pins.req && pins.req.textContent !== (merged ? 'merged' : 'request')) pins.req.textContent = merged ? 'merged' : 'request'
    if (t < 5.35) anchors.req.set(reqSlot.x + 0.85, VIEW_Y + reqSlot.h * 0.65, reqSlot.z + 0.25)
    else if (!merged) arcCurve.getPoint(travel, anchors.req).add(p.set(0.72, 0.1, 0))
    else anchors.req.set(reqSlot.x + 1.15, REPO_Y + reqSlot.h * 0.55, reqSlot.z + 0.45)
  }

  const target = new Vector3(0, -0.05, 0)
  const BASE_AZ = 0.68, BASE_POLAR = 1.12
  let azimuth = BASE_AZ, polar = BASE_POLAR, targetAz = BASE_AZ, targetPolar = BASE_POLAR
  let radius = 16, width = 1, height = 1
  let dragging = false, userMoved = false, lastX = 0, lastY = 0
  const projected = new Vector3()
  const pinTransforms: Partial<Record<Pin, string>> = {}
  const pinSizes: Partial<Record<Pin, readonly [number, number]>> = {}

  function placeCamera() {
    camera.position.set(
      target.x + radius * Math.sin(polar) * Math.sin(azimuth),
      target.y + radius * Math.cos(polar),
      target.z + radius * Math.sin(polar) * Math.cos(azimuth),
    )
    camera.lookAt(target)
  }

  function placePins() {
    for (const key of PINS) {
      const el = pins[key]
      if (!el) continue
      projected.copy(anchors[key]).project(camera)
      const [w, h] = pinSizes[key] ?? [72, 22]
      const x = Math.max(8, Math.min(width - w - 8, (projected.x * 0.5 + 0.5) * width + (key === 'req' ? 10 : -w - 6)))
      const y = Math.max(8, Math.min(height - h - 54, (-projected.y * 0.5 + 0.5) * height - h / 2))
      const transform = `translate3d(${Math.round(x)}px,${Math.round(y)}px,0)`
      if (pinTransforms[key] !== transform) el.style.transform = pinTransforms[key] = transform
    }
  }

  let offset = 0, start = performance.now(), staticTime = STATIC_TIME
  let visible = true, frame = 0, pausedAt: number | null = null, held = false
  const now = () => performance.now()
  const still = () => reduced || held
  const timeAt = (at: number) => still() ? staticTime : (offset + (at - start) / 1000) % LOOP

  function render(t: number) {
    frameAt(t)
    placeCamera()
    renderer.render(scene, camera)
    placePins()
  }

  function tick(at: number) {
    frame = 0
    if (!visible || document.hidden) return
    if (!still() && !userMoved) {
      const elapsed = (at - start) / 1000
      targetAz = BASE_AZ + Math.sin(elapsed * 0.42) * 0.18
      targetPolar = BASE_POLAR + Math.cos(elapsed * 0.31) * 0.03
    }
    const dAz = targetAz - azimuth, dPolar = targetPolar - polar
    azimuth += dAz * 0.14
    polar += dPolar * 0.14
    render(timeAt(at))
    if (!still() || dragging || Math.abs(dAz) > 0.0008 || Math.abs(dPolar) > 0.0008) frame = requestAnimationFrame(tick)
  }

  function schedule() {
    if (!frame && visible && !document.hidden) frame = requestAnimationFrame(tick)
  }

  function pause() {
    cancelAnimationFrame(frame)
    frame = 0
    pausedAt ??= now()
  }

  function resume() {
    if (pausedAt !== null) start += now() - pausedAt
    pausedAt = null
    schedule()
  }

  const onPointerDown = (e: PointerEvent) => {
    if (e.pointerType === 'touch' || e.button !== 0 || matchMedia('(pointer: coarse)').matches) return
    dragging = userMoved = true
    lastX = e.clientX
    lastY = e.clientY
    canvas.setPointerCapture(e.pointerId)
    schedule()
  }
  const onPointerMove = (e: PointerEvent) => {
    if (!dragging) return
    targetAz -= (e.clientX - lastX) * 0.008
    targetPolar = Math.max(0.62, Math.min(1.32, targetPolar - (e.clientY - lastY) * 0.006))
    lastX = e.clientX
    lastY = e.clientY
    schedule()
  }
  const onPointerUp = () => { dragging = false }
  canvas.addEventListener('pointerdown', onPointerDown)
  canvas.addEventListener('pointermove', onPointerMove)
  canvas.addEventListener('pointerup', onPointerUp)
  canvas.addEventListener('pointercancel', onPointerUp)
  const onVisibility = () => {
    if (document.hidden) pause()
    else if (visible) resume()
  }
  document.addEventListener('visibilitychange', onVisibility)

  const intersection = new IntersectionObserver(([entry]) => {
    const was = visible
    visible = entry?.isIntersecting ?? true
    if (!visible) pause()
    else if (!was) resume()
  })
  intersection.observe(stage)
  const resize = new ResizeObserver(entries => {
    for (const key of PINS) {
      const el = pins[key]
      if (el) pinSizes[key] = [el.offsetWidth, el.offsetHeight]
    }
    if (!entries.some(entry => entry.target === stage)) {
      placePins()
      return
    }
    const rect = stage.getBoundingClientRect()
    width = Math.max(1, rect.width)
    height = Math.max(1, rect.height)
    renderer.setSize(width, height, false)
    camera.aspect = width / height
    radius = width < 460 ? 18.6 : width < 640 ? 17 : 16
    camera.updateProjectionMatrix()
    render(timeAt(now()))
  })
  resize.observe(stage)
  for (const el of Object.values(pins)) if (el) resize.observe(el)
  requestAnimationFrame(() => canvas.classList.add('ready'))
  schedule()

  return {
    jump(time) {
      staticTime = offset = time
      start = now()
      render(time)
      schedule()
    },
    setPlaying(playing) {
      if (playing === !held) return
      if (playing) {
        offset = staticTime
        start = now()
      } else {
        staticTime = timeAt(now())
      }
      held = !playing
      schedule()
    },
    refresh() {
      readPalette()
      const next = reducedMotion()
      if (next !== reduced) {
        reduced = next
        offset = staticTime
        start = now()
      }
      render(timeAt(now()))
      schedule()
    },
    dispose() {
      pause()
      intersection.disconnect()
      resize.disconnect()
      document.removeEventListener('visibilitychange', onVisibility)
      scene.traverse(object => {
        if (!(object instanceof Mesh) && !(object instanceof Line)) return
        const { geometry, material } = object as Mesh<BufferGeometry, Material | Material[]>
        geometry.dispose()
        for (const m of Array.isArray(material) ? material : [material]) m.dispose()
      })
      shadow.dispose()
      renderer.dispose()
      renderer.forceContextLoss()
      canvas.remove()
      probe.remove()
    },
  }
}
