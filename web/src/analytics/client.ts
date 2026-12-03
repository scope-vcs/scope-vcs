import { BoundedDelivery } from './delivery'
import { createPrivacyBoundary } from './privacy'
import type { Properties } from './types'

export class AnalyticsClient {
  private readonly delivery = new BoundedDelivery()
  private readonly sanitize: ReturnType<typeof createPrivacyBoundary>
  private readonly disabled: boolean
  private distinctId: string = crypto.randomUUID()
  private properties: Properties = {}

  constructor(origin: string) {
    this.disabled = (navigator as Navigator & { globalPrivacyControl?: boolean }).globalPrivacyControl === true
      || navigator.doNotTrack === '1'
      || navigator.doNotTrack === 'yes'
      || (window as Window & { doNotTrack?: string }).doNotTrack === '1'
    this.sanitize = createPrivacyBoundary(origin)
    if (!this.disabled) {
      window.addEventListener('pagehide', () => this.delivery.flushOnPageHide())
      window.addEventListener('pageshow', () => this.delivery.resume())
    }
  }

  get_distinct_id() {
    return this.distinctId
  }

  get_property(name: string) {
    return this.properties[name]
  }

  register(properties: Properties) {
    Object.assign(this.properties, properties)
  }

  identify(scopeUserId: string) {
    if (this.disabled) return
    this.distinctId = scopeUserId
    this.properties.$user_id = scopeUserId
  }

  reset() {
    this.distinctId = crypto.randomUUID()
    this.properties = {}
  }

  capture(event: string, properties: Properties = {}, occurredAt?: string) {
    if (this.disabled) return
    const capture = this.sanitize({
      event,
      properties: {
        ...this.properties,
        ...properties,
        distinct_id: this.distinctId,
        $process_person_profile: false,
      },
      uuid: crypto.randomUUID(),
      timestamp: occurredAt ?? new Date().toISOString(),
    })
    if (capture) this.delivery.enqueue(capture)
  }
}
