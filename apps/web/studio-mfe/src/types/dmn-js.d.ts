declare module "dmn-js/lib/Modeler" {
  export interface DmnModelerOptions {
    container?: HTMLElement | string;
    width?: string | number;
    height?: string | number;
  }

  export default class DmnModeler {
    constructor(options?: DmnModelerOptions);
    importXML(xml: string): Promise<{ warnings: unknown[] }>;
    saveXML(options?: { format?: boolean }): Promise<{ xml: string }>;
    on(event: string, callback: (...args: unknown[]) => void): void;
    destroy(): void;
  }
}
