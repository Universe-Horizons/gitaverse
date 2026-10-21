/** Small error helpers shared by the stores and services. */
import { AppError, abortReason, err, type Err } from '@git-averse/kernel';

/** `Err(Cancelled | Timeout)` when `signal` has aborted. */
export function abortedErr(signal: AbortSignal | undefined): Err<AppError> | undefined {
  return signal?.aborted === true ? err(abortReason(signal)) : undefined;
}

/** `approve` without username or password stores nothing in git, so it is refused here. */
export function invalidApprove(): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: {
      key: 'error.credentials.approveIncomplete',
      fallback: 'A credential to store needs a username and a password.',
    },
  });
}
