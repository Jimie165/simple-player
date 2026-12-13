export function isAutoMixPlatformSupported(): boolean {
    return import.meta.env.AUTOMIX_SUPPORTED === true;
}
