import {useLocale, useTranslations} from "next-intl";
import {formatNumber} from "utils/generalUtils";

export function useRecapFormat() {
    const t = useTranslations('recap');
    const locale = useLocale();
    const date = (iso: string, options: Intl.DateTimeFormatOptions = {}) =>
        new Intl.DateTimeFormat(locale, {day: 'numeric', month: 'long', timeZone: 'UTC', ...options}).format(new Date(iso));
    const num = (value: number, decimals = 0) => formatNumber(value, decimals, locale);
    return {
        t, date, num,
        /** Message values for an amount of hours; `count` picks the plural form of the number as it is shown. */
        hours: (value: number, decimals = value < 10 ? 1 : 0) => ({count: Number(value.toFixed(decimals)), value: num(value, decimals)}),
        dateTime: (iso: string) => date(iso, {year: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23'}),
    };
}

export type RecapFormat = ReturnType<typeof useRecapFormat>
