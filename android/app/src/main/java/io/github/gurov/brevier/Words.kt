package io.github.gurov.brevier

import org.json.JSONObject

/**
 * Язык интерфейса на телефоне (`src/lang.rs`). Ключ — английский текст,
 * как в ядре; каталог приходит от ядра одним вызовом при запуске, а язык
 * ядро выбрало по `LocaleList` системы. Нет перевода — остаётся английский.
 * Строки Kotlin собирает в каталог `po/update.py`: `tr(…)`, `trn(…)`.
 */
object Words {
    @Volatile private var code = "en"
    @Volatile private var strings: Map<String, List<String>> = emptyMap()

    /** Код языка интерфейса — для `lang` своих страниц и переносов. */
    val language: String get() = code

    fun load(json: JSONObject) {
        val table = HashMap<String, List<String>>()
        val got = json.optJSONObject("strings") ?: JSONObject()
        for (key in got.keys()) {
            val forms = got.optJSONArray(key) ?: continue
            table[key] = List(forms.length()) { forms.optString(it) }
        }
        strings = table
        code = json.optString("code", "en")
    }

    fun one(english: String): String = strings[english]?.firstOrNull() ?: english

    /** Номер формы числа (CLDR, целые) — как `Lang::plural` в ядре. */
    private fun plural(n: Long): Int = when (code) {
        "ru" -> {
            val ten = n % 10
            val hundred = n % 100
            when {
                ten == 1L && hundred != 11L -> 0
                ten in 2L..4L && hundred !in 12L..14L -> 1
                else -> 2
            }
        }
        else -> if (n == 1L) 0 else 1
    }

    fun counted(one: String, other: String, n: Long): String {
        val form = strings[one]?.getOrNull(plural(n)) ?: if (n == 1L) one else other
        return form.replace("{n}", n.toString())
    }
}

/** Перевод строки на язык интерфейса. */
fun tr(english: String): String = Words.one(english)

/** Число со словом: `{n}` заменяется числом, форма — по правилам языка. */
fun trn(one: String, other: String, n: Long): String = Words.counted(one, other, n)

fun trn(one: String, other: String, n: Int): String = Words.counted(one, other, n.toLong())

/** Подставить значения на место `{имя}` (как `lang::fill` в ядре). */
fun fillIn(template: String, vararg values: Pair<String, String>): String {
    var out = template
    for ((name, value) in values) out = out.replace("{$name}", value)
    return out
}
