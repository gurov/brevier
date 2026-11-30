#!/bin/sh
# Выпуск в Google Play: AAB на дорожку через Play Developer API.
#
#   packaging/play.sh <файл.aab> <дорожка> <заметки.txt>
#
# Дорожка — `production`, `beta` (открытый тест), `alpha` (закрытый тест)
# или `internal`. Заметки — текст «What's new» на en-US, не длиннее 500 знаков
# (так велит Play); берём `fastlane/…/changelogs/<versionCode>.txt` —
# тот же, что видит F-Droid.
#
# Ключа сервисного аккаунта в секретах нет. Вход — Workload Identity
# Federation: Google верит OIDC-токену GitHub от этого репозитория (условие
# на `gurov/brevier` и теги `v*` записано в пуле), меняет его на свой
# федеративный, а тот — на токен сервисного аккаунта на десять минут.
# Сервисный аккаунт приглашён в Play Console и может только выпускать.
# Нужны переменные GCP_WORKLOAD_IDENTITY_PROVIDER (projects/<номер>/
# locations/global/workloadIdentityPools/<пул>/providers/<поставщик>)
# и GCP_SERVICE_ACCOUNT (почта аккаунта); OIDC-токен GitHub выдаёт задаче
# с `id-token: write`.
#
# Руками, не из CI: PLAY_ACCESS_TOKEN — готовый токен, например
# `gcloud auth print-access-token --impersonate-service-account=<почта>
# --scopes=https://www.googleapis.com/auth/androidpublisher` (у кого есть
# право выдавать токены этому аккаунту).
#
# Сторонних действий нет нарочно: GitHub пускает в выпуск только свои
# и три закреплённых, а здесь хватает curl и jq.
set -eu

aab=$1
track=$2
notes=$3
package=io.github.gurov.brevier
api=https://androidpublisher.googleapis.com/androidpublisher/v3/applications/$package
upload=https://androidpublisher.googleapis.com/upload/androidpublisher/v3/applications/$package

fail() {
    echo "::error::$*" >&2
    exit 1
}

test -f "$aab" || fail "no bundle at $aab"
test -f "$notes" || fail "no release notes at $notes"
case $track in
production | beta | alpha | internal) ;;
*) fail "unknown track '$track': production, beta, alpha or internal" ;;
esac
# Play отказывает заметкам длиннее 500 знаков — знаков, а не байтов.
length=$(jq -Rrs 'rtrimstr("\n") | length' "$notes")
test "$length" -le 500 || fail "$notes is $length characters; Google Play takes 500"

# Ответ с ошибкой — в журнал целиком: по коду 403 не понять, что не так.
call() {
    curl --silent --show-error --fail-with-body "$@"
}

# Поле ответа; нет его — шаг не удался, и сказать об этом здесь, а не
# тремя запросами позже словами «no access token».
field() {
    value=$(jq -r "$1")
    test -n "$value" && test "$value" != null || fail "$2"
    printf '%s' "$value"
}

access_token() {
    if [ -n "${PLAY_ACCESS_TOKEN:-}" ]; then
        printf '%s' "$PLAY_ACCESS_TOKEN"
        return
    fi
    : "${GCP_WORKLOAD_IDENTITY_PROVIDER:?set GCP_WORKLOAD_IDENTITY_PROVIDER}"
    : "${GCP_SERVICE_ACCOUNT:?set GCP_SERVICE_ACCOUNT}"
    : "${ACTIONS_ID_TOKEN_REQUEST_URL:?the job needs permissions: id-token: write}"
    audience="//iam.googleapis.com/$GCP_WORKLOAD_IDENTITY_PROVIDER"
    github=$(call -G -H "Authorization: Bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN" \
        --data-urlencode "audience=https:$audience" "$ACTIONS_ID_TOKEN_REQUEST_URL" |
        field .value "GitHub did not give an OIDC token")
    federated=$(jq -n --arg audience "$audience" --arg token "$github" '{
        grantType: "urn:ietf:params:oauth:grant-type:token-exchange",
        audience: $audience,
        scope: "https://www.googleapis.com/auth/cloud-platform",
        requestedTokenType: "urn:ietf:params:oauth:token-type:access_token",
        subjectTokenType: "urn:ietf:params:oauth:token-type:jwt",
        subjectToken: $token
    }' | call -H 'Content-Type: application/json' --data @- \
        https://sts.googleapis.com/v1/token |
        field .access_token "Google STS did not take GitHub's token: check the pool's condition")
    call -H "Authorization: Bearer $federated" -H 'Content-Type: application/json' \
        --data '{"scope":["https://www.googleapis.com/auth/androidpublisher"],"lifetime":"600s"}' \
        "https://iamcredentials.googleapis.com/v1/projects/-/serviceAccounts/$GCP_SERVICE_ACCOUNT:generateAccessToken" |
        field .accessToken "no token for $GCP_SERVICE_ACCOUNT: the pool needs roles/iam.workloadIdentityUser on it"
}

token=$(access_token)
# Токен — секрет: в журнал GitHub он не попадёт даже по ошибке.
echo "::add-mask::$token"
auth="Authorization: Bearer $token"

# Правка (edit) — черновик изменений: всё в ней уходит разом при commit или
# не уходит вовсе. Упало посредине — черновик снимаем, чтобы не висел.
edit=$(call -X POST -H "$auth" -H 'Content-Length: 0' "$api/edits" |
    field .id "Google Play did not open an edit: is the service account invited in Play Console?")
abandon() {
    curl --silent -X DELETE -H "$auth" "$api/edits/$edit" > /dev/null || true
}
trap abandon EXIT

echo "Uploading $aab"
code=$(call -X POST -H "$auth" -H 'Content-Type: application/octet-stream' \
    --data-binary @"$aab" "$upload/edits/$edit/bundles?uploadType=media" |
    field .versionCode "the upload did not return a version code")
echo "Version code $code goes to the $track track"

jq -n --arg track "$track" --arg code "$code" --rawfile notes "$notes" '{
    track: $track,
    releases: [{
        versionCodes: [$code],
        status: "completed",
        releaseNotes: [{language: "en-US", text: ($notes | rtrimstr("\n"))}]
    }]
}' | call -X PUT -H "$auth" -H 'Content-Type: application/json' --data @- \
    "$api/edits/$edit/tracks/$track" > /dev/null

# После commit выпуск уходит на проверку Google; с «управляемой публикацией»
# в Console он ждёт там кнопки мейнтейнера.
call -X POST -H "$auth" -H 'Content-Length: 0' "$api/edits/$edit:commit" > /dev/null
trap - EXIT
echo "Sent to Google Play: version code $code, track $track"
