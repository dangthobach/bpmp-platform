declare module "cmmn-js/lib/Modeler" {
  export interface CmmnCanvas {
    zoom(level?: number | "fit-viewport"): number;
  }

  export interface CmmnCommandStack {
    undo(): void;
    redo(): void;
    canUndo(): boolean;
    canRedo(): boolean;
  }

  export interface CmmnEventBus {
    on(event: string | string[], callback: (...args: unknown[]) => void): void;
    off(event: string | string[], callback: (...args: unknown[]) => void): void;
  }

  export interface CmmnModelerOptions {
    container?: HTMLElement | string;
    keyboard?: { bindTo?: Window | Document | HTMLElement };
  }

  export default class CmmnModeler {
    constructor(options?: CmmnModelerOptions);
    importXML(
      xml: string,
      done?: (err?: Error | null) => void,
    ): Promise<{ warnings: unknown[] }> | void;
    saveXML(
      options?: { format?: boolean },
      done?: (err: Error | null, xml?: string) => void,
    ): Promise<{ xml: string }> | void;
    get(service: "canvas"): CmmnCanvas;
    get(service: "commandStack"): CmmnCommandStack;
    get(service: "eventBus"): CmmnEventBus;
    get(service: string): unknown;
    destroy(): void;
  }
}
