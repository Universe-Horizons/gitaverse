import { AppError, err, type Err } from '@git-averse/kernel';

type Params = Readonly<Record<string, string | number>>;

function make(
  code: 'InvalidArgument' | 'ParseError' | 'Conflict',
  key: string,
  fallback: string,
  params: Params,
): Err<AppError> {
  // Params are numbers and fixed identifiers only: never file content (it may hold secrets).
  return err(AppError.create({ code, message: { key, fallback, params }, details: { ...params } }));
}

/** `ParseError`: conflict markers that do not form well-ordered regions. */
export function conflictParseError(key: string, fallback: string, params: Params): Err<AppError> {
  return make('ParseError', key, fallback, params);
}

/** `InvalidArgument`: a chunk index, line pick or option the file cannot satisfy. */
export function conflictArgumentError(
  key: string,
  fallback: string,
  params: Params,
): Err<AppError> {
  return make('InvalidArgument', key, fallback, params);
}

/** `Conflict`: the merge result is not complete (unresolved chunks or markers left). */
export function conflictUnresolvedError(
  key: string,
  fallback: string,
  params: Params,
): Err<AppError> {
  return make('Conflict', key, fallback, params);
}
