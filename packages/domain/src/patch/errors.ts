import { AppError, err, type Err } from '@git-averse/kernel';

type Params = Readonly<Record<string, string | number>>;

function make(
  code: 'InvalidArgument' | 'Unsupported' | 'ParseError',
  key: string,
  fallback: string,
  params?: Params,
): Err<AppError> {
  return err(
    AppError.create({
      code,
      message: params === undefined ? { key, fallback } : { key, fallback, params },
      details: params === undefined ? {} : { ...params },
    }),
  );
}

/** `InvalidArgument`: the selection or the diff does not describe something a patch can express. */
export function invalidPatchArgument(
  key: string,
  fallback: string,
  params?: Params,
): Err<AppError> {
  return make('InvalidArgument', key, fallback, params);
}

/** `Unsupported`: a valid input this module cannot turn into a text patch (binary, copies, ...). */
export function unsupportedPatch(key: string, fallback: string, params?: Params): Err<AppError> {
  return make('Unsupported', key, fallback, params);
}

/** `ParseError`: patch text that is not a well-formed unified diff. */
export function patchParseError(key: string, fallback: string, params?: Params): Err<AppError> {
  return make('ParseError', key, fallback, params);
}
