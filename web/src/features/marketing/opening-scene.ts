import {
  AdditiveBlending, BoxGeometry, BufferGeometry, Color, DataTexture, Float32BufferAttribute, Group, LinearFilter, LinearMipmapLinearFilter,
  MathUtils, Mesh, MeshBasicMaterial, PerspectiveCamera, PlaneGeometry, Points, PointsMaterial, Scene, ShaderMaterial, SRGBColorSpace, Vector2, WebGLRenderer,
  type Material,
} from 'three'
import { createWalk, createWalkers, glide, type Axis } from './opening-figure'

export type OpeningScene = {
  setShot(shot: number): void
  setOpen(open: readonly boolean[]): void
  setContributor(door: number, inside: boolean): void
  flare(): void
  dispose(): void
}

export type Stop = { section: HTMLElement; gate: HTMLElement }

const DOORS = 5
const SPACING = 7
const ROW = DOORS * SPACING
const POST = 0.7
const OPENING = 4.6
const HEIGHT = 12
const LINTEL = 0.9
const DEPTH = 1.4
const SWING = 1.95
const AJAR = 0.045
const EYE = 2.4
const LANE = 5.6
const THRESHOLD = 0.05
const FIGURE_HEIGHT = 2.6
const FIGURE_PIXELS = 56
const FOV = 34
const GLIDE_SECONDS = 0.15
const GLIDE_LIMIT = 8
const MIN_RATIO = 0.75
const REFRESH_SAMPLES = 8
const LENS = 2 * Math.tan(MathUtils.degToRad(FOV / 2))
const NIGHT = 0x161716
const DAWN = 0x9fa7a1
const LIGHT = 0xf2f2ef
const MERGED = 0x6ad4ae
const doorX = (index: number) => (index - (DOORS - 1) / 2) * SPACING

const world = `
  uniform float uOpen[${DOORS}];
  uniform float uFlare;
  uniform vec3 uLight;
  uniform vec3 uNight;
  uniform vec3 uDawn;
  varying vec3 vWorld;
  varying vec3 vFacing;
  varying vec2 vSurface;
  float doorX(int i) { return (float(i) - ${((DOORS - 1) / 2).toFixed(1)}) * ${SPACING.toFixed(1)}; }
  float grain(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
  float ridge(float x, float seed) { return sin(x * 3.1 + seed) * 0.5 + sin(x * 7.3 + seed * 2.1) * 0.27 + sin(x * 15.7 + seed * 3.7) * 0.1; }
  vec3 sky(vec2 view) {
    float up = max(view.y, 0.0);
    float glow = exp(-up * 7.5) * (0.42 + 0.58 * exp(-view.x * view.x * 3.2));
    vec3 color = mix(uNight, uDawn, glow);
    float far = 0.022 + 0.014 * ridge(view.x * 2.0, 1.7);
    float near = 0.010 + 0.010 * ridge(view.x * 2.6, 4.2);
    color = mix(color, color * 0.80, 1.0 - smoothstep(far - 0.0012, far + 0.0012, view.y));
    return mix(color, color * 0.76, 1.0 - smoothstep(near - 0.0012, near + 0.0012, view.y));
  }
`

const worldVertex = `
  varying vec3 vWorld;
  varying vec3 vFacing;
  varying vec2 vSurface;
  void main() {
    vec4 world = modelMatrix * vec4(position, 1.0);
    float side = world.y < -0.001 ? -1.0 : 1.0;
    vWorld = vec3(world.x, abs(world.y), world.z);
    vFacing = normalize(mat3(modelMatrix) * normal) * vec3(1.0, side, 1.0);
    vSurface = uv;
    gl_Position = projectionMatrix * viewMatrix * world;
  }
`

const skyFragment = `
  ${world}
  void main() {
    vec3 ray = vWorld - cameraPosition;
    vec3 color = sky(ray.xy / -ray.z);
    gl_FragColor = vec4(color, 1.0);
    #include <colorspace_fragment>
    gl_FragColor.rgb += (grain(gl_FragCoord.xy) - 0.5) / 180.0;
  }
`

const dayFragment = `
  ${world}
  void main() {
    vec3 ray = vWorld - cameraPosition;
    vec2 view = ray.xy / -ray.z;
    float far = 0.034 + 0.016 * ridge(view.x * 2.0, 0.6);
    float near = 0.016 + 0.012 * ridge(view.x * 2.6, 2.9);
    vec3 color = mix(vec3(1.06), vec3(0.62, 0.70, 0.67), smoothstep(0.0, 0.34, view.y));
    color += 0.35 * exp(-length(vec2(view.x * 1.3, view.y - 0.05)) * 9.0);
    color = mix(color, vec3(0.56, 0.67, 0.62), 1.0 - smoothstep(far - 0.001, far + 0.001, view.y));
    color = mix(color, vec3(0.36, 0.50, 0.44), 1.0 - smoothstep(near - 0.001, near + 0.001, view.y));
    color = mix(color, vec3(0.92, 0.96, 0.93), 1.0 - smoothstep(-0.045, 0.002, view.y));
    gl_FragColor = vec4(color * uLight * (1.0 + uFlare * 0.3), 1.0);
    #include <colorspace_fragment>
  }
`

const floorFragment = `
  ${world}
  uniform vec2 uFigure;
  uniform float uBack;
  void main() {
    vec2 p = vWorld.xz;
    float light = 0.0;
    for (int i = 0; i < ${DOORS}; i++) {
      float open = uOpen[i];
      float d = max(p.y, 0.0);
      float wide = ${(OPENING / 2).toFixed(2)} * open;
      float beam = 1.0 - smoothstep(wide * 0.75 + d * 0.06, wide + 0.3 + d * 0.42, abs(p.x - doorX(i)));
      vec2 from = vec2(doorX(i), -4.0);
      vec2 ray = p - from;
      vec2 person = uFigure - from;
      float along = dot(person, ray) / max(dot(ray, ray), 0.001);
      float shade = step(along, 1.0) * step(0.0, along) * (1.0 - smoothstep(0.12, 0.45 + max(p.y - uFigure.y, 0.0) * 0.07, length(person - ray * along)));
      light += open * beam * (1.0 - shade * 0.75 * exp(-max(p.y - uFigure.y, 0.0) * 0.06)) * smoothstep(-0.8, 0.2, p.y) / (1.0 + d * 0.09 + d * d * 0.004);
    }
    float feet = dot(p - uFigure, p - uFigure);
    float away = max(-p.y, 0.0);
    vec3 ray = vWorld - cameraPosition;
    vec3 horizon = sky(vec2(ray.x / -ray.z, 0.0));
    vec3 ground = mix(uNight * 1.5, uDawn * 0.34, exp(-max(p.y, 0.0) * 0.055));
    vec3 color = mix(ground, horizon, 1.0 - exp(-away * 0.012)) + uLight * light * 0.62 * (1.0 + uFlare * 0.6);
    color += uLight * exp(-feet * 0.22) * 0.075 * (1.0 - uBack);
    color *= 1.0 - 0.6 * exp(-feet * 5.0);
    gl_FragColor = vec4(color, 0.86);
    #include <colorspace_fragment>
    gl_FragColor.rgb += (grain(gl_FragCoord.xy) - 0.5) / 180.0;
  }
`

const stoneFragment = `
  ${world}
  uniform sampler2D uMap;
  void main() {
    float light = 0.28 + max(dot(vFacing, vec3(-0.30, 0.66, 0.69)), 0.0) * 0.42;
    for (int i = 0; i < ${DOORS}; i++) {
      vec3 inside = vec3(doorX(i), 5.0, -1.4) - vWorld;
      vec3 bounce = vec3(doorX(i), 0.4, 5.0) - vWorld;
      float near = length(inside);
      float low = length(bounce);
      light += uOpen[i] * max(dot(vFacing, inside / near), 0.0) * 9.0 / (1.0 + near * near * 0.12);
      light += uOpen[i] * max(dot(vFacing, bounce / low), 0.0) * 3.2 / (1.0 + low * low * 0.07);
    }
    vec3 color = mix(uDawn, uLight, 0.25) * texture2D(uMap, vSurface).r * light * 0.62 * (1.0 + uFlare * 0.4);
    gl_FragColor = vec4(color, 1.0);
    #include <colorspace_fragment>
  }
`

const figureVertex = `
  varying vec3 vWorld;
  varying vec3 vFacing;
  varying vec3 vTone;
  void main() {
    vec4 world = modelMatrix * vec4(position, 1.0);
    float side = world.y < 0.0 ? -1.0 : 1.0;
    vWorld = vec3(world.x, abs(world.y), world.z);
    vFacing = normalize(mat3(modelMatrix) * normal) * vec3(1.0, side, 1.0);
    vTone = color;
    gl_Position = projectionMatrix * viewMatrix * world;
  }
`

const figureFragment = `
  uniform vec3 uLight;
  uniform float uBack;
  varying vec3 vWorld;
  varying vec3 vFacing;
  varying vec3 vTone;
  void main() {
    vec3 facing = normalize(vFacing);
    float front = 0.42 + max(dot(facing, vec3(-0.38, 0.55, 0.74)), 0.0) * 0.95;
    float shade = 0.17 + max(dot(facing, vec3(-0.38, 0.55, 0.74)), 0.0) * 0.26;
    float pack = smoothstep(0.08, 0.3, vTone.g - vTone.r);
    float rim = pow(1.0 - max(dot(facing, normalize(cameraPosition - vWorld)), 0.0), 2.6);
    vec3 color = vTone * mix(front, shade * (1.0 + pack * 1.9), uBack) + uLight * rim * mix(0.42, 0.16, uBack);
    gl_FragColor = vec4(color, 1.0);
    #include <colorspace_fragment>
  }
`

const glowFragment = `
  ${world}
  uniform float uAmount;
  void main() {
    vec2 q = vec2((vSurface.x - 0.5) * 2.0, (vSurface.y - 0.5) * 2.0);
    vec2 edge = max(abs(q) - vec2(0.24, 0.52), 0.0) / vec2(0.76, 0.48);
    float light = pow(max(1.0 - length(edge), 0.0), 2.6) * uAmount * 0.26 * smoothstep(0.80, 1.20, max(abs(q.x) / 0.25, abs(q.y) / 0.526)) * (1.0 + uFlare);
    gl_FragColor = vec4(uLight, light);
  }
`

function draw(width: number, height: number, paint: (context: CanvasRenderingContext2D) => void) {
  const canvas = document.createElement('canvas')
  canvas.width = width
  canvas.height = height
  const context = canvas.getContext('2d')
  if (!context) throw new Error('2D canvas is unavailable')
  paint(context)
  const texture = new DataTexture(context.getImageData(0, 0, width, height).data, width, height)
  texture.flipY = true
  texture.generateMipmaps = true
  texture.magFilter = LinearFilter
  texture.minFilter = LinearMipmapLinearFilter
  texture.needsUpdate = true
  return texture
}

function random(seed: number) {
  let state = seed
  return () => {
    state = (state * 1664525 + 1013904223) % 4294967296
    return state / 4294967296
  }
}

function plaster(context: CanvasRenderingContext2D, width: number, height: number, seed: number) {
  const next = random(seed)
  context.fillStyle = '#c4c4c4'
  context.fillRect(0, 0, width, height)
  for (let i = 0; i < 160; i++) {
    context.fillStyle = `rgba(${next() > 0.5 ? '255,255,255' : '0,0,0'},${0.01 + next() * 0.025})`
    context.fillRect(next() * width, next() * height, 1 + next() * 5, 20 + next() * 160)
  }
}

function leafTexture() {
  return draw(256, 1024, context => {
    plaster(context, 256, 1024, 21)
    for (const [y, tall] of [[44, 640], [732, 248]] as const) {
      context.fillStyle = 'rgba(0,0,0,.3)'
      context.fillRect(30, y, 196, tall)
      context.fillStyle = 'rgba(255,255,255,.4)'
      context.fillRect(35, y + 5, 191, tall - 5)
      context.fillStyle = '#bababa'
      context.fillRect(35, y + 5, 186, tall - 10)
    }
  })
}

function refreshInterval() {
  return new Promise<number>(resolve => {
    let last = 0
    let fastest = Infinity
    let samples = 0
    const sample = (now: number) => {
      if (last) fastest = Math.min(fastest, (now - last) / 1000)
      last = now
      if (samples++ < REFRESH_SAMPLES) requestAnimationFrame(sample)
      else resolve(fastest)
    }
    requestAnimationFrame(sample)
  })
}

type Listeners = { onAligned: (stop: number, amount: number) => void; onReady: () => void }

export function mountOpening(stage: HTMLElement, stops: readonly Stop[], listeners: Listeners): OpeningScene {
  const renderer = new WebGLRenderer({ antialias: true, powerPreference: 'high-performance' })
  try {
    return buildOpening(stage, stops, renderer, listeners)
  } catch (error) {
    renderer.dispose()
    renderer.forceContextLoss()
    renderer.domElement.remove()
    throw error
  }
}

function buildOpening(stage: HTMLElement, stops: readonly Stop[], renderer: WebGLRenderer, { onAligned, onReady }: Listeners): OpeningScene {
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches
  renderer.outputColorSpace = SRGBColorSpace
  renderer.setClearColor(NIGHT)
  renderer.domElement.setAttribute('aria-hidden', 'true')
  stage.prepend(renderer.domElement)

  const scene = new Scene()
  const camera = new PerspectiveCamera(FOV, 1, 0.5, 700)
  const openness = Array.from({ length: DOORS }, () => 0)
  const flare = { value: 0 }
  const tint = { value: new Color(LIGHT) }
  const paper = new Color(LIGHT)
  const green = new Color(MERGED)
  const morning = new Color(DAWN)
  const dawn = { value: new Color(DAWN) }
  const figureAt = { value: new Vector2(0, LANE) }
  const back = { value: 1 }
  const shared = { uOpen: { value: openness }, uFlare: flare, uLight: tint, uNight: { value: new Color(NIGHT) }, uDawn: dawn }
  const wall = draw(128, 512, context => plaster(context, 128, 512, 5))
  const panel = leafTexture()
  const surface = (fragmentShader: string, uniforms = {}) => new ShaderMaterial({ vertexShader: worldVertex, fragmentShader, uniforms: { ...shared, ...uniforms } })

  const backdrop = new Mesh(new PlaneGeometry(2400, 1200), surface(skyFragment))
  backdrop.position.set(0, 600, -240)
  scene.add(backdrop)

  const day = surface(dayFragment)
  const frameStone = surface(stoneFragment, { uMap: { value: wall } })
  const leafStone = surface(stoneFragment, { uMap: { value: panel } })
  const metal = new MeshBasicMaterial({ color: 0xd9dad5 })
  const figureMaterial = new ShaderMaterial({ vertexShader: figureVertex, fragmentShader: figureFragment, vertexColors: true, uniforms: { uLight: tint, uBack: back } })
  const leafWidth = OPENING / 2 - 0.02
  const daylight = new PlaneGeometry(OPENING, HEIGHT)
  const post = new BoxGeometry(POST, HEIGHT + LINTEL, DEPTH)
  const lintel = new BoxGeometry(OPENING, LINTEL, DEPTH)
  const leftLeaf = new BoxGeometry(leafWidth, HEIGHT - 0.06, 0.24).translate(leafWidth / 2, 0, 0)
  const rightLeaf = new BoxGeometry(leafWidth, HEIGHT - 0.06, 0.24).translate(-leafWidth / 2, 0, 0)
  const handle = new BoxGeometry(0.08, 0.95, 0.5)
  const leaves: Mesh[][] = []

  function gateway() {
    const group = new Group()
    for (let index = 0; index < DOORS; index++) {
      const x = doorX(index)
      const light = new Mesh(daylight, day)
      light.position.set(x, HEIGHT / 2, -DEPTH / 2)
      const top = new Mesh(lintel, frameStone)
      top.position.set(x, HEIGHT + LINTEL / 2, 0)
      group.add(light, top)
      for (const side of [-1, 1]) {
        const upright = new Mesh(post, frameStone)
        upright.position.set(x + side * (OPENING + POST) / 2, (HEIGHT + LINTEL) / 2, 0)
        const leaf = new Mesh(side < 0 ? leftLeaf : rightLeaf, leafStone)
        leaf.position.set(x + side * OPENING / 2, HEIGHT / 2, DEPTH / 2 - 0.12)
        const pull = new Mesh(handle, metal)
        pull.position.set(-side * (leafWidth - 0.16), -2.3, 0)
        leaf.add(pull)
        group.add(upright, leaf)
        ;(leaves[index] ??= []).push(leaf)
      }
    }
    return group
  }

  const reflection = gateway()
  reflection.scale.y = -1
  const walkers = createWalkers(figureMaterial)
  reflection.add(walkers[1].root)
  scene.add(gateway(), walkers[0].root, reflection)
  const walk = createWalk(walkers, LANE, THRESHOLD)

  const floorMaterial = surface(floorFragment, { uFigure: figureAt, uBack: back })
  floorMaterial.transparent = true
  const floor = new Mesh(new PlaneGeometry(1600, 470).rotateX(-Math.PI / 2), floorMaterial)
  floor.position.z = -5
  floor.renderOrder = 1
  scene.add(floor)

  const glows = openness.map((_, index) => {
    const amount = { value: 0 }
    const material = surface(glowFragment, { uAmount: amount })
    material.transparent = true
    material.depthWrite = false
    material.blending = AdditiveBlending
    const glow = new Mesh(new PlaneGeometry(OPENING * 4, HEIGHT * 1.9), material)
    glow.position.set(doorX(index), HEIGHT / 2, 3.2)
    glow.renderOrder = 2
    scene.add(glow)
    return amount
  })

  const mote = draw(32, 32, context => {
    const gradient = context.createRadialGradient(16, 16, 0, 16, 16, 16)
    gradient.addColorStop(0, '#fff')
    gradient.addColorStop(1, 'rgba(255,255,255,0)')
    context.fillStyle = gradient
    context.fillRect(0, 0, 32, 32)
  })
  const next = random(3)
  const motes = Array.from({ length: 160 }, () => [(next() - 0.5) * 40, next() * 11, 1 + next() * 16]).flat()
  const dust = new Points(
    new BufferGeometry().setAttribute('position', new Float32BufferAttribute(motes, 3)),
    new PointsMaterial({ color: LIGHT, map: mote, size: 0.12, transparent: true, opacity: 0.5, depthWrite: false, blending: AdditiveBlending }),
  )
  dust.renderOrder = 3
  scene.add(dust)

  scene.traverse(object => {
    object.updateMatrix()
    object.matrixAutoUpdate = false
  })
  for (const { root } of walkers) root.traverse(object => {
    object.matrixAutoUpdate = true
  })
  const moving = [...leaves.flat(), dust]

  const places = stops.map(() => ({ scale: 1, x: 0, y: 0, top: 0 }))
  const placeAt = (index: number) => places[MathUtils.clamp(index, 0, places.length - 1)] ?? { scale: 1, x: 0, y: 0, top: 0 }
  let target = openness.map(() => false)
  let focus = doorX(1)
  let inside = false
  let goal = 0
  const shot: Axis = { at: 0, speed: 0 }
  let aligned = -1
  let nearest = 0
  let zoom = 1
  let width = 0
  let height = 0
  let ratio = Math.min(devicePixelRatio || 1, 1.5)
  let pointerX = 0
  let pointerY = 0
  let lookX = 0
  let lookY = 0
  let last = 0
  let elapsed = 0
  let slowFrames = 0
  let refresh = 1 / 60
  let frame = 0
  let visible = true
  let disposed = false
  let compiled = false
  let settled = false
  let walking = false
  let active = 0

  function measure() {
    const track = stage.parentElement ?? stage
    const from = track.getBoundingClientRect()
    stops.forEach(({ section, gate }, index) => {
      const rect = gate.getBoundingClientRect()
      const place = placeAt(index)
      place.scale = rect.width / ROW
      place.x = rect.left + rect.width / 2 - from.left
      place.y = rect.bottom - from.top
      place.top = section.getBoundingClientRect().top - from.top
      if (index) return
      place.scale = width / height < 0.8 ? width / (SPACING * 3 + 1) : Math.min(place.scale, rect.height / (HEIGHT + LINTEL))
    })
  }

  function applyDoors(seconds: number) {
    for (let index = 0; index < DOORS; index++) {
      const occupied = walk.z.at < LANE - 1.6 && Math.abs(walk.x.at - doorX(index)) < OPENING / 2
      const goal = target[index] || occupied ? 1 : 0
      const wait = 0.35 + Math.abs(index - 2) * 0.28
      const now = openness[index] ?? 0
      const value = still ? goal : elapsed < wait ? now : MathUtils.damp(now, goal, goal ? 2 : 3.4, seconds)
      openness[index] = value
      const angle = AJAR + (SWING - AJAR) * value
      leaves[index]?.forEach((leaf, side) => {
        leaf.rotation.y = side % 2 === 0 ? -angle : angle
      })
      const glow = glows[index]
      if (glow) glow.value = 0.12 + value * 0.88
    }
  }

  function placeFigure(seconds: number) {
    const mix = still ? Math.min(Math.round(shot.at), 1) : MathUtils.smoothstep(shot.at, 0.1, 0.8)
    const larger = MathUtils.clamp(FIGURE_PIXELS / (FIGURE_HEIGHT * zoom), 1, 1.5)
    const scale = MathUtils.lerp(1, larger, mix)
    const depth = height / (LENS * placeAt(Math.round(shot.at)).scale)
    const centred = (depth - (inside ? THRESHOLD : LANE)) / (depth + DEPTH / 2)
    if (still) walk.place(focus * mix * centred, inside, scale)
    const walking = !still && walk.step(focus * mix * centred, inside, scale, elapsed, seconds)
    figureAt.value.set(walk.x.at, walk.z.at)
    back.value = openness.reduce((sum, open, index) => sum + open * (1 - MathUtils.smoothstep(Math.abs(walk.x.at - doorX(index)), OPENING / 2 - 0.5, OPENING / 2 + 0.4)), 0)
    return walking
  }

  function placeCamera(seconds: number) {
    const index = MathUtils.clamp(Math.floor(shot.at), 0, places.length - 2)
    const from = placeAt(index)
    const to = placeAt(index + 1)
    const part = MathUtils.clamp(shot.at - index, 0, 1)
    const mix = still ? Math.round(part) : MathUtils.smootherstep(part, 0, 1)
    const intro = still ? 0 : Math.pow(1 - Math.min(elapsed / 3, 1), 3) * 0.16
    const scale = Math.exp(MathUtils.lerp(Math.log(from.scale), Math.log(to.scale), mix)) * (1 - intro)
    zoom = scale
    lookX = MathUtils.damp(lookX, still ? 0 : pointerX, 2, seconds)
    lookY = MathUtils.damp(lookY, still ? 0 : pointerY, 2, seconds)
    const x = lookX * 2.6 + (still ? 0 : Math.sin(elapsed * 0.17) * 0.5)
    const y = EYE - lookY * 0.35
    dawn.value.copy(morning).multiplyScalar(MathUtils.lerp(1, 0.36, index ? 1 : mix))
    camera.position.set(x, y, height / (LENS * scale))
    camera.updateMatrixWorld()
    camera.updateProjectionMatrix()
    const across = MathUtils.lerp(from.x, to.x, mix) / width * 2 - 1
    const down = 1 - (MathUtils.lerp(from.y, to.y, mix) - MathUtils.lerp(from.top, to.top, part)) / height * 2
    camera.projectionMatrix.elements[8] = -(across + x * scale * 2 / width)
    camera.projectionMatrix.elements[9] = -(down + y * scale * 2 / height)
    camera.projectionMatrixInverse.copy(camera.projectionMatrix).invert()
  }

  function followScroll(seconds: number) {
    if (still || !elapsed || (Math.abs(goal - shot.at) < 0.0004 && Math.abs(shot.speed) < 0.004)) Object.assign(shot, { at: goal, speed: 0 })
    else glide(shot, goal, GLIDE_SECONDS, GLIDE_LIMIT, seconds)
    const near = Math.round(shot.at)
    const next = MathUtils.clamp(1 - Math.abs(shot.at - near) * 6, 0, 1) * MathUtils.clamp(1.1 - Math.abs(goal - shot.at) * 12, 0, 1)
    if (next === aligned && near === nearest) return
    aligned = next
    nearest = near
    onAligned(near, next)
  }

  function render(now: number) {
    frame = 0
    if (disposed || !visible || document.hidden || !width) return
    if (last && !still && !walking && shot.at === goal && now - last < (settled ? 24 : 10)) {
      request()
      return
    }
    const raw = last ? (now - last) / 1000 : 1 / 60
    const seconds = Math.min(raw, 0.1)
    last = now
    followScroll(seconds)
    elapsed += seconds
    flare.value = still ? 0 : MathUtils.damp(flare.value, 0, 1.4, seconds)
    tint.value.copy(paper).lerp(green, Math.min(flare.value, 1) * 0.8)
    applyDoors(seconds)
    placeCamera(seconds)
    walking = placeFigure(seconds)
    if (walking || shot.at !== goal) active = now
    if (!still) dust.position.set(Math.sin(elapsed * 0.05) * 1.5, Math.sin(elapsed * 0.08) * 0.5, 0)
    for (const object of moving) object.updateMatrix()
    slowFrames = !settled && raw > refresh * 1.6 && raw < 0.5 ? slowFrames + 1 : Math.max(0, slowFrames - 1)
    if (slowFrames > 18 && ratio > MIN_RATIO && !walking && shot.at === goal) {
      ratio = Math.max(MIN_RATIO, ratio * 0.8)
      slowFrames = 0
      renderer.setPixelRatio(ratio)
    }
    renderer.render(scene, camera)
    settled = elapsed > 5 && now - active > 2200
    if (!still) request()
  }

  function wakeUp() {
    active = performance.now()
    settled = false
    request()
  }

  function request() {
    if (!frame && !disposed && compiled) frame = requestAnimationFrame(render)
  }

  const resize = new ResizeObserver(() => {
    width = stage.clientWidth
    height = stage.clientHeight
    if (!width || !height) return
    renderer.setPixelRatio(ratio)
    renderer.setSize(width, height)
    camera.aspect = width / height
    measure()
    request()
  })
  resize.observe(stage)
  if (stage.parentElement) resize.observe(stage.parentElement)
  for (const { section, gate } of stops) {
    resize.observe(section)
    resize.observe(gate)
    if (gate.parentElement) resize.observe(gate.parentElement)
  }
  const intersection = new IntersectionObserver(entries => {
    visible = entries.at(-1)?.isIntersecting ?? false
    last = 0
    if (visible) request()
  })
  intersection.observe(stage)
  const wake = () => {
    last = 0
    request()
  }
  const move = (event: PointerEvent) => {
    if (event.pointerType === 'touch') return
    pointerX = event.clientX / innerWidth * 2 - 1
    pointerY = event.clientY / innerHeight * 2 - 1
    wakeUp()
  }
  document.addEventListener('visibilitychange', wake)
  if (!still) window.addEventListener('pointermove', move, { passive: true })

  void Promise.all([renderer.compileAsync(scene, camera), refreshInterval()]).then(([, interval]) => {
    if (disposed) return
    refresh = Math.max(interval, 1 / 60)
    compiled = true
    request()
    requestAnimationFrame(onReady)
  })

  return {
    setShot(value) {
      if (value === goal) return
      goal = value
      wakeUp()
    },
    setOpen(open) {
      if (open.every((value, index) => value === target[index])) return
      target = [...open]
      wakeUp()
    },
    setContributor(door, through) {
      if (focus === doorX(door) && inside === through) return
      focus = doorX(door)
      inside = through
      wakeUp()
    },
    flare() {
      flare.value = 1.5
      wakeUp()
    },
    dispose() {
      disposed = true
      cancelAnimationFrame(frame)
      resize.disconnect()
      intersection.disconnect()
      document.removeEventListener('visibilitychange', wake)
      window.removeEventListener('pointermove', move)
      scene.traverse(object => {
        if (!(object instanceof Mesh || object instanceof Points)) return
        const { geometry, material } = object as Mesh<BufferGeometry, Material>
        geometry.dispose()
        material.dispose()
      })
      for (const texture of [wall, panel, mote]) texture.dispose()
      renderer.dispose()
      renderer.forceContextLoss()
      renderer.domElement.remove()
    },
  }
}
