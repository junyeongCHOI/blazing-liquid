export class LiquidError extends Error {}

/** Precompiled partials, shareable between templates. */
export class Partials {
  /** Throws a `LiquidError` if one of the sources is invalid. */
  constructor(sources?: Record<string, string>);
}

export interface Limits {
  renderLength?: number;
  renderScore?: number;
  assignScore?: number;
  cumulativeRenderScore?: number;
  cumulativeAssignScore?: number;
  /** What filters may read and return during the whole render: bytes of text and items of arrays. */
  filterScore?: number;
}
export interface RenderOptions {
  /** Throw the first render error instead of writing it into the output. */
  strict?: boolean;
  /** Time used by `'now' | date`; milliseconds or a `Date`. */
  now?: number | Date;
  /** Local time zone, in seconds east of UTC. */
  utcOffset?: number;
  limits?: Limits;
}

export class Template {
  /** Throws a `LiquidError` if `source` is invalid. */
  constructor(source: string, partials?: Partials);
  /**
   * The variables that the template may read from its data, each once, in order of appearance.
   * Those it always sets before it reads them are left out, and partials are not looked into.
   * `self` stands for any variable, as in `{{ self[name] }}`.
   */
  variables(): string[];
  /**
   * Only the properties that the template reads are looked up. Values follow `JSON.stringify`:
   * `toJSON` is honoured, functions and `undefined` are ignored.
   */
  render(data?: object, options?: RenderOptions): string;
}
