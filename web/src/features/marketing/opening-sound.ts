export type Score = {
  schedule(until: number): void
  setOpen(open: readonly boolean[]): void
  setShot(shot: number): void
  merge(): void
}

type Chord = { bass: number; keys: readonly number[] }

const BEAT = 60 / 76
const STEP = BEAT / 2
const SWING = STEP * 0.18
const BAR = 8
const LEVEL = 0.9
const DOOR_NOTES = [74, 76, 78, 81, 83]
const PAN = [-0.5, -0.25, 0, 0.25, 0.5]
const CHORDS: readonly Chord[] = [
  { bass: 43, keys: [59, 62, 66, 69] },
  { bass: 45, keys: [59, 61, 64, 69] },
  { bass: 42, keys: [57, 61, 64, 69] },
  { bass: 47, keys: [57, 61, 62, 66] },
  { bass: 43, keys: [59, 62, 66, 69] },
  { bass: 45, keys: [61, 64, 66, 71] },
  { bass: 38, keys: [61, 64, 66, 69] },
  { bass: 38, keys: [57, 62, 64, 66] },
]
const MELODY = [
  [1, null, 2, null, 3, null, null, 4],
  [null, null, 3, null, 2, null, 1, null],
  [2, null, null, 3, null, null, 1, null],
  [0, null, 1, null, 2, null, null, null],
  [1, null, 2, null, 3, null, 4, null],
  [null, 4, null, 3, null, null, 2, null],
  [2, null, 1, null, 0, null, 2, null],
  [3, null, null, null, 4, null, null, null],
] as const

const pitch = (note: number) => 440 * 2 ** ((note - 69) / 12)

function noise(context: BaseAudioContext, seconds: number, shape: (white: number, progress: number) => number) {
  const buffer = context.createBuffer(2, Math.floor(context.sampleRate * seconds), context.sampleRate)
  for (let channel = 0; channel < 2; channel++) {
    const data = buffer.getChannelData(channel)
    for (let i = 0; i < data.length; i++) data[i] = shape(Math.random() * 2 - 1, i / data.length)
  }
  return buffer
}

export function createScore(context: BaseAudioContext, output: AudioNode, initial: readonly boolean[]): Score {
  const gain = (value: number, ...targets: AudioNode[]) => {
    const node = context.createGain()
    node.gain.value = value
    for (const target of targets) node.connect(target)
    return node
  }
  const filter = (type: BiquadFilterType, frequency: number, target: AudioNode) => {
    const node = context.createBiquadFilter()
    node.type = type
    node.frequency.value = frequency
    node.connect(target)
    return node
  }

  const limiter = context.createDynamicsCompressor()
  limiter.threshold.value = -12
  limiter.ratio.value = 8
  limiter.connect(output)
  const mix = gain(LEVEL, limiter)
  const wow = context.createDelay(0.1)
  wow.delayTime.value = 0.02
  wow.connect(mix)
  const drift = context.createOscillator()
  drift.frequency.value = 0.45
  const depth = gain(0.0009)
  drift.connect(depth).connect(wow.delayTime)
  drift.start()
  const tape = filter('lowpass', 3200, wow)
  const room = context.createConvolver()
  room.buffer = noise(context, 1.8, (white, progress) => white * (1 - progress) ** 2.5)
  room.connect(gain(0.26, tape))
  const echo = context.createDelay(2)
  echo.delayTime.value = STEP * 3
  const again = gain(0.3, echo)
  echo.connect(again)
  echo.connect(gain(0.32, tape, room))

  const keys = gain(1, tape, room)
  const bells = gain(1, tape, room, echo)
  const pad = filter('lowpass', 900, gain(1, tape, room))

  const crackle = context.createBufferSource()
  crackle.buffer = noise(context, 3, white => Math.abs(white) > 0.99985 ? white * 0.7 : white * 0.012)
  crackle.loop = true
  crackle.connect(filter('highpass', 500, gain(0.09, tape)))
  crackle.start()
  const brush = noise(context, 0.4, (white, progress) => white * (1 - progress) ** 4)

  function sample(midi: number, seconds: number, attack: number, partials: readonly (readonly [ratio: number, level: number, decay: number])[]) {
    const rate = context.sampleRate
    const buffer = context.createBuffer(1, Math.floor(rate * seconds), rate)
    const data = buffer.getChannelData(0)
    for (const [ratio, level, decay] of partials) {
      const turn = 2 * Math.PI * pitch(midi) * ratio / rate
      const fade = Math.exp(-1 / (rate * decay))
      const ring = 2 * Math.cos(turn) * fade
      const loss = fade * fade
      let before = 0
      let now = Math.sin(turn) * fade * level
      for (let i = 1; i < data.length; i++) {
        data[i] = (data[i] ?? 0) + now
        const after = ring * now - loss * before
        before = now
        now = after
      }
    }
    for (let i = 0; i < data.length; i++) data[i] = (data[i] ?? 0) * Math.min(i / rate / attack, 1) * Math.min((data.length - i) / rate / 0.3, 1)
    return { buffer, midi }
  }

  const keyTone = sample(64, 3.4, 0.01, [[1, 1, 0.85], [2, 0.22, 0.4], [4, 0.06, 0.08]])
  const bellTone = sample(78, 1.6, 0.005, [[1, 1, 0.34], [3, 0.12, 0.06]])
  const padTone = sample(64, 5, 0.8, [[0.9965, 1, 2.2], [1.0035, 1, 2.2], [2.99, 0.11, 2.2], [3.01, 0.11, 2.2]])
  const bassTone = sample(43, 1.8, 0.018, [[1, 1, 0.42], [2, 0.16, 0.2]])

  function strike(tone: ReturnType<typeof sample>, midi: number, at: number, peak: number, target: AudioNode) {
    const source = context.createBufferSource()
    source.buffer = tone.buffer
    source.playbackRate.value = 2 ** ((midi - tone.midi) / 12)
    source.connect(gain(peak, target))
    source.start(at)
  }

  const places = PAN.map(pan => {
    const place = context.createStereoPanner()
    place.pan.value = pan
    place.connect(bells)
    return place
  })

  function bell(door: number, at: number, peak: number, lift = 0) {
    strike(bellTone, (DOOR_NOTES[door] ?? 74) + lift, at, peak, places[door] ?? bells)
  }

  function hit(at: number, peak: number, type: BiquadFilterType, frequency: number, rate = 1) {
    const source = context.createBufferSource()
    source.buffer = brush
    source.playbackRate.value = rate
    source.connect(filter(type, frequency, gain(peak, tape, room)))
    source.start(at)
  }

  function kick(at: number, peak: number) {
    const drum = context.createOscillator()
    drum.frequency.setValueAtTime(105, at)
    drum.frequency.exponentialRampToValueAtTime(46, at + 0.09)
    const envelope = context.createGain()
    envelope.gain.setValueAtTime(peak, at)
    envelope.gain.setTargetAtTime(0, at + 0.02, 0.07)
    drum.connect(envelope).connect(tape)
    drum.start(at)
    drum.stop(at + 0.5)
  }

  let open = initial
  let step = 0
  let next = context.currentTime + 0.1

  function play(index: number, at: number) {
    const bar = Math.floor(index / BAR)
    const beat = index % BAR
    const chord = CHORDS[bar % CHORDS.length]
    if (!chord) return
    const loose = Math.random() * 0.012
    if (beat === 0) {
      for (const midi of chord.keys) strike(padTone, midi, at, 0.02, pad)
      chord.keys.forEach((midi, order) => strike(keyTone, midi, at + order * 0.022 + loose, 0.05, keys))
      strike(bassTone, chord.bass, at, 0.15, tape)
    }
    if (beat === 5) chord.keys.slice(1).forEach((midi, order) => strike(keyTone, midi, at + order * 0.015 + loose, 0.03, keys))
    if (beat === 5) strike(bassTone, chord.bass + (bar % 2 ? 7 : 12), at, 0.08, tape)
    const door = MELODY[bar % MELODY.length]?.[beat]
    if (typeof door === 'number' && open[door]) bell(door, at + loose, 0.06)
    if (bar < 2) return
    if (beat === 0 || beat === 5) kick(at, beat ? 0.17 : 0.24)
    if (beat === 2 || beat === 6) hit(at + 0.008, 0.075, 'bandpass', 1700, 1.3)
    hit(at, beat % 2 ? 0.016 : 0.028, 'highpass', 6500, 3)
  }

  return {
    schedule(until) {
      if (next < context.currentTime) next = context.currentTime + 0.05
      while (next < until) {
        play(step, next + (step % 2 ? SWING : 0))
        step++
        next += STEP
      }
    },
    setOpen(value) {
      const now = context.currentTime
      if (context.state === 'running') value.forEach((shared, door) => {
        if (shared === open[door]) return
        if (shared) {
          bell(door, now + door * 0.05, 0.055)
          bell(door, now + door * 0.05 + 0.11, 0.045, 12)
          hit(now, 0.03, 'bandpass', 700, 0.45)
        } else hit(now, 0.07, 'lowpass', 260, 0.6)
      })
      open = [...value]
    },
    setShot(shot) {
      const now = context.currentTime
      tape.frequency.setTargetAtTime(3200 + Math.min(shot, 1) * 1800, now, 0.5)
      mix.gain.setTargetAtTime(LEVEL * (1 - Math.min(Math.max(shot - 1, 0), 1)), now, 0.2)
    },
    merge() {
      const now = context.currentTime
      DOOR_NOTES.forEach((_, door) => bell(door, now + door * 0.09, 0.07, door > 2 ? 12 : 0))
      for (const [order, midi] of [50, 57, 62, 66, 69].entries()) strike(keyTone, midi, now + 0.42 + order * 0.02, 0.05, keys)
    },
  }
}

export function startSound(open: readonly boolean[], shot: number) {
  const context = new AudioContext({ latencyHint: 'playback' })
  const volume = context.createGain()
  volume.gain.value = 0
  volume.connect(context.destination)
  const score = createScore(context, volume, open)
  score.setShot(shot)
  let wanted = true
  let timer = 0
  const beat = window.setInterval(() => {
    if (context.state === 'running') score.schedule(context.currentTime + 0.5)
  }, 120)
  const apply = () => {
    window.clearTimeout(timer)
    const playing = wanted && !document.hidden
    volume.gain.setTargetAtTime(playing ? 1 : 0, context.currentTime, playing ? 0.5 : 0.12)
    if (playing) void context.resume()
    else timer = window.setTimeout(() => void context.suspend(), 700)
  }
  document.addEventListener('visibilitychange', apply)
  apply()
  return {
    ...score,
    setPlaying(playing: boolean) {
      wanted = playing
      apply()
    },
    dispose() {
      window.clearInterval(beat)
      window.clearTimeout(timer)
      document.removeEventListener('visibilitychange', apply)
      void context.close()
    },
  }
}
