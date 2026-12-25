export const SIGN_IN_REQUIRED_HEADER = 'x-scope-sign-in-required'

export class SignInRequiredError extends Error {
  constructor() {
    super('Sign in required.')
    this.name = 'SignInRequiredError'
  }
}

export class SignInNotRenewedError extends Error {
  constructor() {
    super('Your sign-in could not be renewed. Check your connection and try again.')
    this.name = 'SignInNotRenewedError'
  }
}
