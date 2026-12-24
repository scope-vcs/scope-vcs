import {
  BufferGeometry, CapsuleGeometry, Color, CylinderGeometry, ExtrudeGeometry, Float32BufferAttribute, Group, MathUtils, Mesh, Shape, SphereGeometry,
  type Material,
} from 'three'
import { mergeGeometries } from 'three/examples/jsm/utils/BufferGeometryUtils.js'

const HIP = 1.31
const KNEE = -0.63
const SHOULDER = 2.09
const ELBOW = -0.44
const JACKET = 0xc3c8c2
const TROUSERS = 0x79827c
const SKIN = 0xc08e72
const HAIR = 0x4a382e
const SHOE = 0xf2f2ef
const PACK = 0x6ad4ae
const POCKET = 0x45ab87

type Walker = { root: Group; body: Group; torso: Mesh; arms: Group[]; elbows: Mesh[]; legs: Group[]; knees: Mesh[] }

function paint(geometry: BufferGeometry, hex: number, x: number, y: number, z: number) {
  const part = geometry.index ? geometry.toNonIndexed() : geometry
  const color = new Color(hex)
  const count = part.getAttribute('position').count
  part.setAttribute('color', new Float32BufferAttribute(Array.from({ length: count }, () => [color.r, color.g, color.b]).flat(), 3))
  return part.translate(x, y, z)
}

function slab(width: number, height: number, depth: number, radius: number) {
  const x = width / 2 - radius
  const y = height / 2 - radius
  const shape = new Shape()
    .absarc(x, y, radius, 0, Math.PI / 2)
    .absarc(-x, y, radius, Math.PI / 2, Math.PI)
    .absarc(-x, -y, radius, Math.PI, Math.PI * 1.5)
    .absarc(x, -y, radius, Math.PI * 1.5, Math.PI * 2)
  return new ExtrudeGeometry(shape, { depth, bevelSize: 0.03, bevelThickness: 0.03, bevelSegments: 2, curveSegments: 4 }).translate(0, 0, -depth / 2)
}

const limb = (radius: number, length: number) => new CapsuleGeometry(radius, length, 4, 10)

export function createWalkers(material: Material) {
  const torso = mergeGeometries([
    paint(limb(0.285, 0.36).scale(1.04, 1, 0.68), JACKET, 0, 1.77, 0),
    paint(new SphereGeometry(0.255, 14, 10).scale(1, 0.85, 0.76), TROUSERS, 0, 1.33, 0),
    paint(new CylinderGeometry(0.075, 0.09, 0.2, 10), SKIN, 0, 2.2, 0),
    paint(new SphereGeometry(0.155, 14, 10).scale(0.95, 1.2, 1.05), SKIN, 0, 2.41, -0.02),
    paint(new SphereGeometry(0.172, 14, 10), HAIR, 0, 2.47, 0.03),
    paint(slab(0.4, 0.58, 0.09, 0.08), PACK, 0, 1.81, 0.25),
    paint(slab(0.29, 0.2, 0.03, 0.04), POCKET, 0, 1.68, 0.33),
  ])
  const upperArm = paint(limb(0.105, 0.34), JACKET, 0, -0.2, 0)
  const forearm = mergeGeometries([
    paint(limb(0.098, 0.26), JACKET, 0, -0.13, 0),
    paint(new SphereGeometry(0.085, 10, 8), SKIN, 0, -0.38, 0),
  ])
  const thigh = paint(limb(0.135, 0.5), TROUSERS, 0, -0.32, 0)
  const shin = mergeGeometries([
    paint(limb(0.118, 0.46), TROUSERS, 0, -0.24, 0),
    paint(limb(0.105, 0.18).rotateX(Math.PI / 2), SHOE, 0, -0.57, -0.07),
  ])

  function walker(): Walker {
    const root = new Group()
    const body = new Group()
    const middle = new Mesh(torso, material)
    root.add(body)
    body.add(middle)
    const joint = (x: number, y: number, upper: BufferGeometry, lower: BufferGeometry, bend: number) => {
      const pivot = new Group()
      pivot.position.set(x, y, 0)
      const hinge = new Mesh(lower, material)
      hinge.position.y = bend
      pivot.add(new Mesh(upper, material), hinge)
      body.add(pivot)
      return { pivot, hinge }
    }
    const arms = [-0.325, 0.325].map(x => joint(x, SHOULDER, upperArm, forearm, ELBOW))
    const legs = [-0.135, 0.135].map(x => joint(x, HIP, thigh, shin, KNEE))
    return {
      root, body, torso: middle,
      arms: arms.map(({ pivot }) => pivot), elbows: arms.map(({ hinge }) => hinge),
      legs: legs.map(({ pivot }) => pivot), knees: legs.map(({ hinge }) => hinge),
    }
  }
  return [walker(), walker()] as const
}

export type Axis = { at: number; speed: number }

export function glide(axis: Axis, goal: number, time: number, limit: number, seconds: number) {
  const omega = 2 / time
  const step = omega * seconds
  const decay = 1 / (1 + step + 0.48 * step * step + 0.235 * step * step * step)
  const change = MathUtils.clamp(axis.at - goal, -limit * time, limit * time)
  const pull = (axis.speed + omega * change) * seconds
  const from = axis.at
  axis.speed = (axis.speed - omega * pull) * decay
  axis.at = from - change + (change + pull) * decay
}

export function createWalk(walkers: readonly Walker[], lane: number, threshold: number) {
  const x: Axis = { at: 0, speed: 0 }
  const z: Axis = { at: lane, speed: 0 }
  let heading = 0
  let spin = 0
  let phase = 0
  let effort = 0

  function pose(elapsed: number, scale: number) {
    const stride = Math.min(effort * 3, 1)
    const breath = Math.sin(elapsed * 1.7) * (1 - stride)
    for (const { root, body, torso, arms, elbows, legs, knees } of walkers) {
      root.position.set(x.at, 0, z.at)
      root.rotation.y = -heading
      root.scale.setScalar(scale)
      body.position.y = (-0.09 * Math.sin(phase) ** 2 + 0.05 * effort) * stride
      body.rotation.x = -0.2 * effort
      torso.rotation.y = Math.sin(phase) * 0.12 * stride
      torso.scale.y = 1 + breath * 0.004
      for (const side of [0, 1] as const) {
        const swing = phase + side * Math.PI
        const leg = legs[side]
        const knee = knees[side]
        const arm = arms[side]
        const elbow = elbows[side]
        if (!leg || !knee || !arm || !elbow) continue
        leg.rotation.x = Math.sin(swing) * (0.48 + effort * 0.34) * stride + effort * 0.12
        knee.rotation.x = -Math.max(0, Math.cos(swing - 0.35)) * (0.75 + effort * 0.65) * stride - 0.12 * stride
        arm.rotation.x = -Math.sin(swing) * (0.42 + effort * 0.4) * stride + breath * 0.015
        arm.rotation.z = (side ? 1 : -1) * (0.07 + breath * 0.01)
        elbow.rotation.x = 0.16 + effort * 1.05
      }
    }
  }

  return {
    x, z,
    place(goalX: number, inside: boolean, scale: number) {
      Object.assign(x, { at: goalX, speed: 0 })
      Object.assign(z, { at: inside ? threshold : lane, speed: 0 })
      heading = spin = effort = 0
      pose(0, scale)
    },
    step(goalX: number, inside: boolean, scale: number, elapsed: number, seconds: number) {
      const across = Math.abs(goalX - x.at)
      const clear = z.at > lane - 1.6
      glide(z, inside && across < 0.7 ? threshold : lane, 0.4, 6.5, seconds)
      glide(x, clear || across < 0.7 ? goalX : x.at, 0.45, 9.5, seconds)
      const speed = Math.hypot(x.speed, z.speed)
      const goal = speed > 0.9 ? Math.atan2(x.speed, -z.speed) : 0
      const turn = Math.atan2(Math.sin(goal - heading), Math.cos(goal - heading))
      spin = MathUtils.damp(spin, MathUtils.clamp(turn * 7, -9, 9), 20, seconds)
      heading += spin * seconds
      effort = MathUtils.damp(effort, Math.min(speed / 15, 1), 12, seconds)
      phase = (phase + speed * seconds * Math.PI / (MathUtils.lerp(1.5, 2.9, effort) * scale)) % (Math.PI * 2)
      pose(elapsed, scale)
      return speed > 0.02 || Math.abs(turn) > 0.01 || across > 0.01
    },
  }
}
