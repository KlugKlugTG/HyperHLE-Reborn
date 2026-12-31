/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The texts of the pages about accounts, posts and other players. Those that
//! the app picker also has are in its `strings`.

use crate::environment::app_picker::localization::Language;

/// In the order of [languages](Language): English, Arabic, Russian, Ukrainian,
/// Polish, German, French, Spanish, Italian, Portuguese, Dutch, Turkish.
macro_rules! texts {
    ($($key:ident: $($text:literal)+;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub(super) enum T {
            $($key,)*
        }
        #[cfg(test)]
        const ALL: &[T] = &[$(T::$key,)*];
        fn all_of(key: T) -> &'static [&'static str; 12] {
            match key {
                $(T::$key => &[$($text,)+],)*
            }
        }
    };
}

pub(super) fn text(language: Language, key: T) -> &'static str {
    let index = match language {
        Language::English => 0,
        Language::Arabic => 1,
        Language::Russian => 2,
        Language::Ukrainian => 3,
        Language::Polish => 4,
        Language::German => 5,
        Language::French => 6,
        Language::Spanish => 7,
        Language::Italian => 8,
        Language::Portuguese => 9,
        Language::Dutch => 10,
        Language::Turkish => 11,
    };
    all_of(key)[index]
}
/// In the language of the interface.
pub(super) fn say(key: T) -> &'static str {
    text(super::super::language(), key)
}
/// Puts the values in the places of `{}`.
pub(super) fn format(language: Language, key: T, values: &[&str]) -> String {
    let mut parts = text(language, key).split("{}");
    let mut text = parts.next().unwrap_or_default().to_string();
    for (value, part) in values.iter().zip(parts) {
        text.push_str(value);
        text.push_str(part);
    }
    text
}

texts! {
    AboutYou:
        "About You" "نبذة عنك" "О себе" "Про себе" "O Tobie" "Über dich" "À propos de vous"
        "Sobre ti" "Su di te" "Sobre ti" "Over jou" "Hakkında";
    AddPhoto:
        "Add a Photo" "إضافة صورة" "Добавить фото" "Додати фото" "Dodaj zdjęcie"
        "Foto hinzufügen" "Ajouter une photo" "Añadir foto" "Aggiungi foto" "Adicionar foto"
        "Foto toevoegen" "Fotoğraf Ekle";
    AdminMadeCode:
        "An administrator made a recovery code for your account. If you didn't ask for it, tell \
         us."
        "أنشأ مسؤول رمز استرداد لحسابك. إذا لم تطلبه فأخبرنا."
        "Администратор создал код восстановления для вашего аккаунта. Если вы его не просили, \
         сообщите нам."
        "Адміністратор створив код відновлення для вашого облікового запису. Якщо ви його не \
         просили, повідомте нас."
        "Administrator utworzył kod odzyskiwania dla Twojego konta. Jeśli o niego nie prosiłeś, \
         daj nam znać."
        "Ein Administrator hat einen Wiederherstellungscode für dein Konto erstellt. Falls du \
         nicht darum gebeten hast, sag uns Bescheid."
        "Un administrateur a créé un code de récupération pour votre compte. Si vous ne l'avez \
         pas demandé, prévenez-nous."
        "Un administrador creó un código de recuperación para tu cuenta. Si no lo pediste, \
         avísanos."
        "Un amministratore ha creato un codice di recupero per il tuo account. Se non l'hai \
         chiesto, avvisaci."
        "Um administrador criou um código de recuperação para a tua conta. Se não o pediste, \
         avisa-nos."
        "Een beheerder heeft een herstelcode voor je account gemaakt. Heb je er niet om \
         gevraagd, laat het ons weten."
        "Bir yönetici hesabın için kurtarma kodu oluşturdu. Sen istemediysen bize bildir.";
    Again:
        "Password Again" "كلمة المرور مجددًا" "Пароль ещё раз" "Пароль ще раз" "Powtórz hasło"
        "Passwort wiederholen" "Répéter le mot de passe" "Repetir contraseña" "Ripeti password"
        "Repetir palavra-passe" "Herhaal wachtwoord" "Parola Tekrar";
    All:
        "All" "الكل" "Все" "Усі" "Wszystkie" "Alle" "Tout" "Todo" "Tutti" "Todos" "Alles"
        "Tümü";
    AllMembers:
        "All Members" "كل الأعضاء" "Все участники" "Усі учасники" "Wszyscy członkowie"
        "Alle Mitglieder" "Tous les membres" "Todos los miembros" "Tutti i membri"
        "Todos os membros" "Alle leden" "Tüm Üyeler";
    Altogether:
        "Altogether" "الإجمالي" "Всего" "Усього" "Łącznie" "Insgesamt" "Au total" "En total"
        "In totale" "No total" "In totaal" "Toplam";
    Answer:
        "Reply" "رد" "Ответить" "Відповісти" "Odpowiedz" "Antworten" "Répondre" "Responder"
        "Rispondi" "Responder" "Antwoorden" "Yanıtla";
    AnsweredYou:
        "{} replied to you" "رد عليك {}" "Новый ответ от {}" "Нова відповідь від {}"
        "Nowa odpowiedź od {}" "{} hat dir geantwortet" "{} vous a répondu" "{} te respondió"
        "{} ti ha risposto" "{} respondeu-te" "{} heeft je geantwoord" "{} sana yanıt verdi";
    Appeal:
        "Appeal" "اعتراض" "Обжалование" "Оскарження" "Odwołanie" "Einspruch" "Recours"
        "Apelación" "Ricorso" "Recurso" "Bezwaar" "İtiraz";
    AppealGranted:
        "Your appeal was granted" "قُبل اعتراضك" "Обжалование принято" "Оскарження прийнято"
        "Odwołanie uwzględniono" "Einspruch angenommen" "Recours accepté" "Apelación aceptada"
        "Ricorso accolto" "Recurso aceite" "Bezwaar toegekend" "İtirazın kabul edildi";
    AppealNote:
        "Write why you think that this is wrong. Someone else will look at it."
        "اكتب لماذا ترى أن هذا خطأ. سينظر فيه شخص آخر."
        "Напишите, почему это решение ошибочно. Его проверит другой человек."
        "Напишіть, чому це рішення хибне. Його перевірить інша людина."
        "Napisz, dlaczego to błąd. Sprawdzi to inna osoba."
        "Schreib, warum das falsch ist. Jemand anderes sieht es sich an."
        "Expliquez pourquoi c'est une erreur. Une autre personne l'examinera."
        "Escribe por qué es un error. Otra persona lo revisará."
        "Scrivi perché è un errore. Lo esaminerà un'altra persona."
        "Escreve porque é um erro. Outra pessoa vai analisar."
        "Schrijf waarom dit onjuist is. Iemand anders bekijkt het."
        "Bunun neden yanlış olduğunu yaz. Başka biri inceleyecek.";
    AppealRefused:
        "Your appeal was refused" "رُفض اعتراضك" "Обжалование отклонено" "Оскарження відхилено"
        "Odwołanie odrzucono" "Einspruch abgelehnt" "Recours refusé" "Apelación rechazada"
        "Ricorso respinto" "Recurso recusado" "Bezwaar afgewezen" "İtirazın reddedildi";
    AppearOffline:
        "Appear Offline" "الظهور كغير متصل" "Невидимый режим" "Невидимий режим"
        "Tryb niewidoczny" "Offline erscheinen" "Apparaître hors ligne" "Aparecer sin conexión"
        "Appari offline" "Aparecer offline" "Offline weergeven" "Çevrimdışı Görün";
    Banned:
        "Account Closed" "الحساب مغلق" "Аккаунт заблокирован" "Обліковий запис заблоковано"
        "Konto zablokowane" "Konto gesperrt" "Compte fermé" "Cuenta cerrada" "Account chiuso"
        "Conta encerrada" "Account gesloten" "Hesap Kapatıldı";
    BeforeAccount:
        "Before the account" "قبل إنشاء الحساب" "До создания аккаунта" "До створення запису"
        "Przed założeniem konta" "Vor dem Konto" "Avant le compte" "Antes de la cuenta"
        "Prima dell'account" "Antes da conta" "Voor het account" "Hesaptan önce";
    Best:
        "Best" "الأفضل" "Лучшие" "Найкращі" "Najlepsze" "Beste" "Meilleurs" "Mejores"
        "Migliori" "Melhores" "Beste" "En İyi";
    BestScore:
        "Best score" "أفضل نتيجة" "Лучший результат" "Найкращий результат" "Najlepszy wynik"
        "Bestes Ergebnis" "Meilleur score" "Mejor puntuación" "Miglior punteggio"
        "Melhor resultado" "Beste score" "En iyi skor";
    BestScores:
        "Best Scores" "أفضل النتائج" "Лучшие результаты" "Найкращі результати"
        "Najlepsze wyniki" "Beste Ergebnisse" "Meilleurs scores" "Mejores puntuaciones"
        "Migliori punteggi" "Melhores resultados" "Beste scores" "En İyi Skorlar";
    BeTheFirst:
        "No results yet. Be the first!" "لا نتائج بعد. كن الأول!"
        "Результатов пока нет. Станьте первым!" "Результатів ще немає. Станьте першим!"
        "Brak wyników. Bądź pierwszy!" "Noch keine Ergebnisse. Sei der Erste!"
        "Pas encore de résultats. Soyez le premier !" "Aún no hay resultados. ¡Sé el primero!"
        "Ancora nessun risultato. Sii il primo!" "Ainda sem resultados. Sê o primeiro!"
        "Nog geen resultaten. Wees de eerste!" "Henüz sonuç yok. İlk sen ol!";
    Block:
        "Block" "حظر" "Заблокировать" "Заблокувати" "Zablokuj" "Blockieren" "Bloquer"
        "Bloquear" "Blocca" "Bloquear" "Blokkeren" "Engelle";
    Blocked:
        "Blocked" "المحظورون" "Заблокированные" "Заблоковані" "Zablokowani" "Blockiert"
        "Bloqués" "Bloqueados" "Bloccati" "Bloqueados" "Geblokkeerd" "Engellenenler";
    BlockNote:
        "You won't see each other's posts and comments anymore."
        "لن يرى أيٌّ منكما منشورات الآخر وتعليقاته."
        "Вы больше не увидите посты и комментарии друг друга."
        "Ви більше не бачитимете дописів і коментарів одне одного."
        "Nie zobaczycie już swoich postów i komentarzy."
        "Ihr seht dann keine Beiträge und Kommentare mehr voneinander."
        "Vous ne verrez plus vos publications et commentaires respectifs."
        "Ya no veréis las publicaciones ni los comentarios del otro."
        "Non vedrete più i post e i commenti l'uno dell'altro."
        "Deixam de ver as publicações e os comentários um do outro."
        "Jullie zien elkaars berichten en reacties niet meer."
        "Artık birbirinizin gönderilerini ve yorumlarını görmeyeceksiniz.";
    BlockQuestion:
        "Block {}?" "حظر {}؟" "Заблокировать {}?" "Заблокувати {}?" "Zablokować {}?"
        "{} blockieren?" "Bloquer {} ?" "¿Bloquear a {}?" "Bloccare {}?" "Bloquear {}?"
        "{} blokkeren?" "{} engellensin mi?";
    BoardsNote:
        "The leaderboards of a game are on the page of the game."
        "لوحات الصدارة الخاصة بلعبة موجودة في صفحة اللعبة."
        "Таблицы лидеров игры находятся на её странице."
        "Таблиці лідерів гри — на її сторінці." "Rankingi gry są na jej stronie."
        "Die Bestenlisten eines Spiels sind auf der Seite des Spiels."
        "Les classements d'un jeu sont sur la page du jeu."
        "Las clasificaciones de un juego están en su página."
        "Le classifiche di un gioco sono nella sua pagina."
        "As classificações de um jogo estão na página do jogo."
        "De ranglijsten van een spel staan op de pagina van het spel."
        "Bir oyunun sıralamaları oyunun sayfasındadır.";
    CantSignIn:
        "I Can't Sign In" "لا أستطيع تسجيل الدخول" "Не удаётся войти" "Не вдається увійти"
        "Nie mogę się zalogować" "Ich kann mich nicht anmelden"
        "Je n'arrive pas à me connecter" "No puedo iniciar sesión" "Non riesco ad accedere"
        "Não consigo iniciar sessão" "Ik kan niet inloggen" "Giriş Yapamıyorum";
    Challenge:
        "Challenge" "تحدٍّ" "Испытание" "Випробування" "Wyzwanie" "Herausforderung" "Défi"
        "Desafío" "Sfida" "Desafio" "Uitdaging" "Meydan Okuma";
    ChallengeNote:
        "Everybody can take part. Only results from now on count."
        "يمكن للجميع المشاركة. تُحسب النتائج من الآن فقط."
        "Участвовать могут все. Считаются только результаты с этого момента."
        "Участь можуть брати всі. Враховуються лише результати відтепер."
        "Każdy może wziąć udział. Liczą się tylko wyniki od teraz."
        "Alle können mitmachen. Nur Ergebnisse ab jetzt zählen."
        "Tout le monde peut participer. Seuls les résultats à venir comptent."
        "Todos pueden participar. Solo cuentan los resultados desde ahora."
        "Tutti possono partecipare. Contano solo i risultati da ora in poi."
        "Todos podem participar. Só contam os resultados a partir de agora."
        "Iedereen kan meedoen. Alleen resultaten vanaf nu tellen."
        "Herkes katılabilir. Yalnızca bundan sonraki sonuçlar sayılır.";
    Challenges:
        "Challenges" "التحديات" "Испытания" "Випробування" "Wyzwania" "Herausforderungen"
        "Défis" "Desafíos" "Sfide" "Desafios" "Uitdagingen" "Meydan Okumalar";
    Change:
        "Change" "تغيير" "Изменить" "Змінити" "Zmień" "Ändern" "Modifier" "Cambiar" "Modifica"
        "Alterar" "Wijzigen" "Değiştir";
    Changed:
        "edited" "معدّل" "изменено" "змінено" "edytowano" "bearbeitet" "modifié" "editado"
        "modificato" "editado" "bewerkt" "düzenlendi";
    ChangePassword:
        "Change Password" "تغيير كلمة المرور" "Изменить пароль" "Змінити пароль" "Zmień hasło"
        "Passwort ändern" "Changer le mot de passe" "Cambiar contraseña" "Cambia password"
        "Alterar palavra-passe" "Wachtwoord wijzigen" "Parolayı Değiştir";
    ChangePost:
        "Change Post" "تعديل المنشور" "Изменить пост" "Змінити допис" "Edytuj post"
        "Beitrag ändern" "Modifier la publication" "Editar publicación" "Modifica post"
        "Alterar publicação" "Bericht wijzigen" "Gönderiyi Düzenle";
    Cheating:
        "Cheating" "غش" "Читерство" "Шахрайство" "Oszustwo" "Betrug" "Triche" "Trampas"
        "Imbroglio" "Batota" "Valsspelen" "Hile";
    CheckedByPerson:
        "checked by a person" "راجعه شخص" "проверено человеком" "перевірено людиною"
        "sprawdzone przez osobę" "von einem Menschen geprüft" "vérifié par une personne"
        "revisado por una persona" "controllato da una persona" "verificado por uma pessoa"
        "door iemand gecontroleerd" "bir kişi doğruladı";
    ChooseFile:
        "Choose a Picture…" "اختيار صورة…" "Выбрать картинку…" "Вибрати зображення…"
        "Wybierz obraz…" "Bild auswählen …" "Choisir une image…" "Elegir imagen…"
        "Scegli immagine…" "Escolher imagem…" "Kies een afbeelding…" "Resim Seç…";
    Code:
        "Code" "الرمز" "Код" "Код" "Kod" "Code" "Code" "Código" "Codice" "Código" "Code" "Kod";
    CodeExpired:
        "The code has expired. Please try again." "انتهت صلاحية الرمز. حاول مجددًا."
        "Срок действия кода истёк. Попробуйте ещё раз."
        "Термін дії коду минув. Спробуйте ще раз." "Kod wygasł. Spróbuj ponownie."
        "Der Code ist abgelaufen. Bitte versuche es noch einmal."
        "Le code a expiré. Réessayez." "El código ha caducado. Inténtalo de nuevo."
        "Il codice è scaduto. Riprova." "O código expirou. Tenta novamente."
        "De code is verlopen. Probeer het opnieuw." "Kodun süresi doldu. Tekrar dene.";
    Codes:
        "Recovery Codes" "رموز الاسترداد" "Коды восстановления" "Коди відновлення"
        "Kody odzyskiwania" "Wiederherstellungscodes" "Codes de récupération"
        "Códigos de recuperación" "Codici di recupero" "Códigos de recuperação" "Herstelcodes"
        "Kurtarma Kodları";
    CodesNote:
        "Write them down. Each works once, and they are the only way back if you lose your \
         password or your phone. They are shown only now."
        "اكتبها في مكان آمن. يعمل كل رمز مرة واحدة، وهي طريقك الوحيد للعودة إن فقدت كلمة المرور \
         أو الهاتف. تظهر الآن فقط."
        "Запишите их. Каждый работает один раз, и без них не вернуться, если вы потеряете \
         пароль или телефон. Они показываются только сейчас."
        "Запишіть їх. Кожен діє один раз, і без них не повернутися, якщо ви втратите пароль або \
         телефон. Вони показуються лише зараз."
        "Zapisz je. Każdy działa raz i tylko one pomogą, gdy stracisz hasło lub telefon. Są \
         pokazane tylko teraz."
        "Schreib sie auf. Jeder gilt einmal, und nur mit ihnen kommst du zurück, wenn du \
         Passwort oder Telefon verlierst. Sie werden nur jetzt gezeigt."
        "Notez-les. Chacun sert une fois ; sans eux, impossible de revenir si vous perdez votre \
         mot de passe ou votre téléphone. Ils ne sont affichés que maintenant."
        "Anótalos. Cada uno sirve una vez y son la única forma de volver si pierdes la \
         contraseña o el teléfono. Solo se muestran ahora."
        "Scrivili. Ognuno vale una volta e sono l'unico modo per rientrare se perdi la password \
         o il telefono. Sono mostrati solo ora."
        "Anota-os. Cada um serve uma vez e são a única forma de voltar se perderes a \
         palavra-passe ou o telemóvel. Só são mostrados agora."
        "Schrijf ze op. Elke code werkt één keer en is de enige weg terug als je je wachtwoord \
         of telefoon verliest. Ze worden alleen nu getoond."
        "Bunları yaz. Her biri bir kez çalışır; parolanı veya telefonunu kaybedersen tek dönüş \
         yolu bunlardır. Yalnızca şimdi gösterilir.";
    Comment:
        "Comment" "تعليق" "Комментарий" "Коментар" "Komentarz" "Kommentar" "Commentaire"
        "Comentario" "Commento" "Comentário" "Reactie" "Yorum";
    Commented:
        "New comment from {}" "تعليق جديد من {}" "Новый комментарий от {}"
        "Новий коментар від {}" "Nowy komentarz od {}" "Neuer Kommentar von {}"
        "Nouveau commentaire de {}" "Nuevo comentario de {}" "Nuovo commento di {}"
        "Novo comentário de {}" "Nieuwe reactie van {}" "{} yorum yaptı";
    Compare:
        "Compare" "مقارنة" "Сравнение" "Порівняння" "Porównanie" "Vergleich" "Comparer"
        "Comparar" "Confronto" "Comparar" "Vergelijken" "Karşılaştır";
    CompareWithMe:
        "Compare with Me" "المقارنة معي" "Сравнить со мной" "Порівняти зі мною"
        "Porównaj ze mną" "Mit mir vergleichen" "Comparer avec moi" "Comparar conmigo"
        "Confronta con me" "Comparar comigo" "Vergelijk met mij" "Benimle Karşılaştır";
    Completed:
        "100%" "100%" "100%" "100%" "100%" "100%" "100%" "100%" "100%" "100%" "100%" "100%";
    CompletedGames:
        "Games at 100%" "ألعاب مكتملة 100%" "Игр на 100%" "Ігор на 100%" "Gry na 100%"
        "Spiele mit 100 %" "Jeux à 100 %" "Juegos al 100 %" "Giochi al 100%" "Jogos a 100%"
        "Spellen op 100%" "%100 Oyunlar";
    ConnectGitHub:
        "Connect GitHub" "ربط GitHub" "Подключить GitHub" "Під'єднати GitHub" "Połącz GitHub"
        "GitHub verbinden" "Associer GitHub" "Conectar GitHub" "Collega GitHub" "Ligar GitHub"
        "GitHub koppelen" "GitHub'ı Bağla";
    ConnectNote:
        "Then you can sign in with GitHub, too." "عندها يمكنك تسجيل الدخول عبر GitHub أيضًا."
        "Тогда вы сможете входить и через GitHub." "Тоді ви зможете входити й через GitHub."
        "Wtedy zalogujesz się też przez GitHub."
        "Dann kannst du dich auch mit GitHub anmelden."
        "Vous pourrez aussi vous connecter avec GitHub."
        "Así también podrás iniciar sesión con GitHub."
        "Così potrai accedere anche con GitHub."
        "Assim também podes iniciar sessão com o GitHub." "Dan kun je ook met GitHub inloggen."
        "Böylece GitHub ile de giriş yapabilirsin.";
    Copy:
        "Copy" "نسخ" "Копировать" "Копіювати" "Kopiuj" "Kopieren" "Copier" "Copiar" "Copia"
        "Copiar" "Kopieer" "Kopyala";
    Create:
        "Create" "إنشاء" "Создать" "Створити" "Utwórz" "Erstellen" "Créer" "Crear" "Crea"
        "Criar" "Maak" "Oluştur";
    Days:
        "{} d ago" "قبل {} يوم" "{} дн. назад" "{} дн. тому" "{} dni temu" "vor {} T."
        "il y a {} j" "hace {} d" "{} g fa" "há {} d" "{} d geleden" "{} gün önce";
    DecisionOver:
        "A sanction has ended" "انتهت عقوبة" "Ограничение снято" "Обмеження знято"
        "Kara dobiegła końca" "Eine Sperre ist aufgehoben" "Une sanction est levée"
        "Una sanción ha terminado" "Una sanzione è terminata" "Uma sanção terminou"
        "Een maatregel is voorbij" "Bir yaptırım sona erdi";
    Decisions:
        "Decisions about You" "قرارات بشأنك" "Решения о вас" "Рішення щодо вас"
        "Decyzje o Tobie" "Entscheidungen über dich" "Décisions vous concernant"
        "Decisiones sobre ti" "Decisioni su di te" "Decisões sobre ti" "Besluiten over jou"
        "Hakkındaki Kararlar";
    Delete:
        "Delete" "حذف" "Удалить" "Видалити" "Usuń" "Löschen" "Supprimer" "Eliminar" "Elimina"
        "Eliminar" "Verwijder" "Sil";
    DeleteAccount:
        "Delete Account" "حذف الحساب" "Удалить аккаунт" "Видалити обліковий запис" "Usuń konto"
        "Konto löschen" "Supprimer le compte" "Eliminar cuenta" "Elimina account"
        "Eliminar conta" "Account verwijderen" "Hesabı Sil";
    Deleted:
        "Deleted" "محذوف" "Удалено" "Видалено" "Usunięto" "Gelöscht" "Supprimé" "Eliminado"
        "Eliminato" "Eliminado" "Verwijderd" "Silindi";
    DeletedAccount:
        "Deleted Account" "حساب محذوف" "Удалённый аккаунт" "Видалений запис" "Usunięte konto"
        "Gelöschtes Konto" "Compte supprimé" "Cuenta eliminada" "Account eliminato"
        "Conta eliminada" "Verwijderd account" "Silinmiş Hesap";
    DeleteNote:
        "Everything about you on the server is deleted, and this can't be undone. What is on \
         this device stays. Write your name to confirm."
        "سيُحذف كل ما يخصك على الخادم نهائيًا. يبقى ما على هذا الجهاز. اكتب اسمك للتأكيد."
        "Всё о вас на сервере будет удалено безвозвратно. Данные на этом устройстве останутся. \
         Для подтверждения напишите своё имя."
        "Усе про вас на сервері буде видалено назавжди. Дані на цьому пристрої залишаться. Для \
         підтвердження напишіть своє ім'я."
        "Wszystko o Tobie na serwerze zostanie trwale usunięte. Dane na tym urządzeniu zostaną. \
         Wpisz swoją nazwę, aby potwierdzić."
        "Alles über dich auf dem Server wird endgültig gelöscht. Was auf diesem Gerät ist, \
         bleibt. Schreib zur Bestätigung deinen Namen."
        "Tout ce qui vous concerne sur le serveur sera supprimé définitivement. Ce qui est sur \
         cet appareil reste. Écrivez votre nom pour confirmer."
        "Todo lo tuyo en el servidor se eliminará para siempre. Lo que hay en este dispositivo \
         se queda. Escribe tu nombre para confirmar."
        "Tutto ciò che ti riguarda sul server sarà eliminato per sempre. Ciò che è su questo \
         dispositivo resta. Scrivi il tuo nome per confermare."
        "Tudo sobre ti no servidor será eliminado para sempre. O que está neste dispositivo \
         fica. Escreve o teu nome para confirmar."
        "Alles over jou op de server wordt voorgoed verwijderd. Wat op dit apparaat staat, \
         blijft. Schrijf je naam om te bevestigen."
        "Sunucuda seninle ilgili her şey kalıcı olarak silinir. Bu cihazdakiler kalır. \
         Onaylamak için adını yaz.";
    DeletePost:
        "Delete this post?" "حذف هذا المنشور؟" "Удалить этот пост?" "Видалити цей допис?"
        "Usunąć ten post?" "Diesen Beitrag löschen?" "Supprimer cette publication ?"
        "¿Eliminar esta publicación?" "Eliminare questo post?" "Eliminar esta publicação?"
        "Dit bericht verwijderen?" "Bu gönderi silinsin mi?";
    DeletePostNote:
        "Its comments are deleted, too." "ستُحذف تعليقاته أيضًا."
        "Комментарии к нему тоже будут удалены." "Коментарі до нього теж буде видалено."
        "Jego komentarze też zostaną usunięte." "Die Kommentare werden auch gelöscht."
        "Ses commentaires seront aussi supprimés." "También se eliminarán sus comentarios."
        "Verranno eliminati anche i commenti." "Os comentários também serão eliminados."
        "De reacties worden ook verwijderd." "Yorumları da silinir.";
    Devices:
        "Signed-In Devices" "الأجهزة المسجّلة" "Устройства" "Пристрої" "Zalogowane urządzenia"
        "Angemeldete Geräte" "Appareils connectés" "Dispositivos conectados"
        "Dispositivi collegati" "Dispositivos ligados" "Ingelogde apparaten"
        "Oturum Açık Cihazlar";
    DisconnectGitHub:
        "Disconnect GitHub?" "فصل GitHub؟" "Отключить GitHub?" "Від'єднати GitHub?"
        "Odłączyć GitHub?" "GitHub trennen?" "Dissocier GitHub ?" "¿Desconectar GitHub?"
        "Scollegare GitHub?" "Desligar o GitHub?" "GitHub loskoppelen?"
        "GitHub bağlantısı kesilsin mi?";
    EachTime:
        "Each Time" "في كل مرة" "За один раз" "За один раз" "Za każdym razem" "Jedes Mal"
        "À chaque fois" "Cada vez" "Ogni volta" "De cada vez" "Elke keer" "Her Seferinde";
    Edit:
        "Edit" "تعديل" "Править" "Змінити" "Edytuj" "Bearbeiten" "Modifier" "Editar" "Modifica"
        "Editar" "Wijzig" "Düzenle";
    EditProfile:
        "Edit Profile" "تعديل الملف الشخصي" "Изменить профиль" "Змінити профіль"
        "Edytuj profil" "Profil bearbeiten" "Modifier le profil" "Editar perfil"
        "Modifica profilo" "Editar perfil" "Profiel wijzigen" "Profili Düzenle";
    EnterCode:
        "Enter the code from your authenticator app, or a recovery code."
        "أدخل الرمز من تطبيق المصادقة أو رمز استرداد."
        "Введите код из приложения-аутентификатора или код восстановления."
        "Введіть код із застосунку-автентифікатора або код відновлення."
        "Wpisz kod z aplikacji uwierzytelniającej lub kod odzyskiwania."
        "Gib den Code aus deiner Authenticator-App oder einen Wiederherstellungscode ein."
        "Saisissez le code de votre application d'authentification ou un code de récupération."
        "Introduce el código de tu app de autenticación o un código de recuperación."
        "Inserisci il codice della tua app di autenticazione o un codice di recupero."
        "Introduz o código da tua app de autenticação ou um código de recuperação."
        "Voer de code uit je authenticator-app in, of een herstelcode."
        "Doğrulama uygulamandaki kodu veya bir kurtarma kodunu gir.";
    Favorite:
        "Favorite" "مفضلة" "Любимая игра" "Улюблена гра" "Ulubiona" "Lieblingsspiel" "Favori"
        "Favorito" "Preferito" "Favorito" "Favoriet" "Favori";
    FavoriteGames:
        "Favorite Games" "الألعاب المفضلة" "Любимые игры" "Улюблені ігри" "Ulubione gry"
        "Lieblingsspiele" "Jeux favoris" "Juegos favoritos" "Giochi preferiti"
        "Jogos favoritos" "Favoriete spellen" "Favori Oyunlar";
    Follow:
        "Follow" "متابعة" "Подписаться" "Підписатися" "Obserwuj" "Folgen" "Suivre" "Seguir"
        "Segui" "Seguir" "Volg" "Takip Et";
    Followers:
        "Followers" "المتابعون" "Подписчики" "Підписники" "Obserwujący" "Follower" "Abonnés"
        "Seguidores" "Follower" "Seguidores" "Volgers" "Takipçiler";
    Following:
        "Following" "المتابَعون" "Подписки" "Підписки" "Obserwowani" "Gefolgt" "Suivis"
        "Siguiendo" "Seguiti" "A seguir" "Volgend" "Takip Edilenler";
    FollowYou:
        "Following You" "يتابعونك" "Подписаны на вас" "Підписані на вас" "Obserwują Cię"
        "Folgen dir" "Vous suivent" "Te siguen" "Ti seguono" "Seguem-te" "Volgen jou"
        "Seni Takip Edenler";
    From:
        "From {}" "من {}" "От {}" "Від {}" "Od {}" "Von {}" "De {}" "De {}" "Da {}" "De {}"
        "Van {}" "Oluşturan: {}";
    Game:
        "Game" "اللعبة" "Игра" "Гра" "Gra" "Spiel" "Jeu" "Juego" "Gioco" "Jogo" "Spel" "Oyun";
    GitHub:
        "Sign In with GitHub" "تسجيل الدخول عبر GitHub" "Войти через GitHub"
        "Увійти через GitHub" "Zaloguj przez GitHub" "Mit GitHub anmelden"
        "Se connecter avec GitHub" "Iniciar sesión con GitHub" "Accedi con GitHub"
        "Iniciar sessão com o GitHub" "Inloggen met GitHub" "GitHub ile Giriş Yap";
    GitHubSteps:
        "1. The page of GitHub opens.\n2. Paste this code there. It is already copied.\n3. Tap \
         “Authorize”."
        "1. تُفتح صفحة GitHub.\n2. الصق هذا الرمز هناك، وقد نُسخ بالفعل.\n3. اضغط «Authorize»."
        "1. Откроется страница GitHub.\n2. Вставьте там этот код — он уже скопирован.\n3. Нажмите \
         «Authorize»."
        "1. Відкриється сторінка GitHub.\n2. Вставте там цей код — його вже скопійовано.\n3. \
         Натисніть «Authorize»."
        "1. Otworzy się strona GitHub.\n2. Wklej tam ten kod. Jest już skopiowany.\n3. Dotknij \
         „Authorize”."
        "1. Die Seite von GitHub öffnet sich.\n2. Füge dort diesen Code ein. Er ist schon \
         kopiert.\n3. Tippe auf „Authorize“."
        "1. La page de GitHub s'ouvre.\n2. Collez-y ce code, il est déjà copié.\n3. Touchez « \
         Authorize »."
        "1. Se abre la página de GitHub.\n2. Pega allí este código; ya está copiado.\n3. Toca \
         «Authorize»."
        "1. Si apre la pagina di GitHub.\n2. Incolla lì questo codice, è già copiato.\n3. Tocca \
         “Authorize”."
        "1. A página do GitHub abre-se.\n2. Cola lá este código; já está copiado.\n3. Toca em \
         “Authorize”."
        "1. De pagina van GitHub wordt geopend.\n2. Plak daar deze code. Die is al \
         gekopieerd.\n3. Tik op ‘Authorize’."
        "1. GitHub sayfası açılır.\n2. Bu kodu oraya yapıştır; zaten kopyalandı.\n3. “Authorize” \
         düğmesine dokun.";
    GitHubTaken:
        "This GitHub account is already connected to another member."
        "حساب GitHub هذا مرتبط بعضو آخر."
        "Этот аккаунт GitHub уже подключён к другому участнику."
        "Цей запис GitHub уже під'єднано до іншого учасника."
        "To konto GitHub jest już połączone z innym członkiem."
        "Dieses GitHub-Konto ist schon mit einem anderen Mitglied verbunden."
        "Ce compte GitHub est déjà associé à un autre membre."
        "Esta cuenta de GitHub ya está conectada a otro miembro."
        "Questo account GitHub è già collegato a un altro membro."
        "Esta conta GitHub já está ligada a outro membro."
        "Dit GitHub-account is al aan een ander lid gekoppeld."
        "Bu GitHub hesabı zaten başka bir üyeye bağlı.";
    GitHubWaiting:
        "Come back here afterwards. The rest happens by itself."
        "ارجع إلى هنا بعد ذلك. الباقي يحدث تلقائيًا."
        "Затем вернитесь сюда. Остальное произойдёт само."
        "Потім поверніться сюди. Решта станеться сама."
        "Potem wróć tutaj. Reszta stanie się sama."
        "Komm danach hierher zurück. Der Rest geht von selbst."
        "Revenez ensuite ici. Le reste est automatique."
        "Después vuelve aquí. El resto es automático."
        "Poi torna qui. Il resto avviene da solo." "Depois volta aqui. O resto é automático."
        "Kom daarna hier terug. De rest gaat vanzelf."
        "Sonra buraya dön. Gerisi kendiliğinden olur.";
    Goal:
        "Goal" "الهدف" "Цель" "Мета" "Cel" "Ziel" "Objectif" "Objetivo" "Obiettivo" "Objetivo"
        "Doel" "Hedef";
    Goodbye:
        "Your account is deleted. Goodbye!" "حُذف حسابك. وداعًا!"
        "Ваш аккаунт удалён. До свидания!" "Ваш обліковий запис видалено. До побачення!"
        "Twoje konto zostało usunięte. Do widzenia!"
        "Dein Konto ist gelöscht. Auf Wiedersehen!" "Votre compte est supprimé. Au revoir !"
        "Tu cuenta se ha eliminado. ¡Adiós!" "Il tuo account è stato eliminato. Addio!"
        "A tua conta foi eliminada. Adeus!" "Je account is verwijderd. Tot ziens!"
        "Hesabın silindi. Hoşça kal!";
    Harassment:
        "Harassment" "مضايقة" "Травля" "Цькування" "Nękanie" "Belästigung" "Harcèlement"
        "Acoso" "Molestie" "Assédio" "Intimidatie" "Taciz";
    HaveIt:
        "{} have it" "لدى {} من اللاعبين" "есть у {}" "має {}" "ma {} graczy" "haben {}"
        "obtenu par {}" "lo tiene el {}" "ce l'ha il {}" "{} têm" "{} heeft dit"
        "Oyuncuların {} kadarında";
    Home:
        "Home" "الرئيسية" "Главная" "Головна" "Start" "Start" "Accueil" "Inicio" "Home"
        "Início" "Start" "Ana Sayfa";
    Hot:
        "Hot" "رائج" "Горячие" "Гарячі" "Gorące" "Beliebt" "Tendances" "Popular" "Popolari"
        "Populares" "Populair" "Popüler";
    HotPosts:
        "Hot Posts" "منشورات رائجة" "Горячие посты" "Гарячі дописи" "Gorące posty"
        "Beliebte Beiträge" "Publications populaires" "Publicaciones populares" "Post popolari"
        "Publicações populares" "Populaire berichten" "Popüler Gönderiler";
    Hours:
        "{} h ago" "قبل {} ساعة" "{} ч назад" "{} год тому" "{} godz. temu" "vor {} Std."
        "il y a {} h" "hace {} h" "{} h fa" "há {} h" "{} u geleden" "{} sa önce";
    HowLong:
        "How Long" "المدة" "Длительность" "Тривалість" "Jak długo" "Wie lange" "Durée"
        "Duración" "Durata" "Duração" "Hoelang" "Süre";
    Impersonation:
        "Pretends to be someone else" "انتحال شخصية" "Выдаёт себя за другого"
        "Видає себе за іншого" "Podszywa się pod kogoś" "Gibt sich als jemand anderes aus"
        "Usurpation d'identité" "Se hace pasar por otro" "Finge di essere un altro"
        "Faz-se passar por outro" "Doet zich voor als een ander" "Başkası gibi davranıyor";
    Inappropriate:
        "Inappropriate" "غير لائق" "Неприемлемое содержание" "Неприйнятний вміст"
        "Nieodpowiednie" "Unangemessen" "Inapproprié" "Inapropiado" "Inappropriato" "Impróprio"
        "Ongepast" "Uygunsuz";
    Invitation:
        "Invitation" "دعوة" "Приглашение" "Запрошення" "Zaproszenie" "Einladung" "Invitation"
        "Invitación" "Invito" "Convite" "Uitnodiging" "Davet";
    Karma:
        "Karma" "التقييم" "Карма" "Карма" "Karma" "Karma" "Karma" "Karma" "Karma" "Karma"
        "Karma" "Karma";
    KeyNote:
        "Enter this key in an authenticator app, then its code below:\n{}\nIt is already copied."
        "أدخل هذا المفتاح في تطبيق مصادقة، ثم اكتب الرمز هنا:\n{}\nوقد نُسخ بالفعل."
        "Введите этот ключ в приложение-аутентификатор, затем его код здесь:\n{}\nОн уже \
         скопирован."
        "Введіть цей ключ у застосунок-автентифікатор, потім його код тут:\n{}\nЙого вже \
         скопійовано."
        "Wpisz ten klucz w aplikacji uwierzytelniającej, a potem podaj jej kod:\n{}\nJest już \
         skopiowany."
        "Gib diesen Schlüssel in einer Authenticator-App ein und dann ihren Code hier:\n{}\nEr \
         ist schon kopiert."
        "Saisissez cette clé dans une application d'authentification, puis son code ici \
         :\n{}\nElle est déjà copiée."
        "Introduce esta clave en una app de autenticación y luego su código aquí:\n{}\nYa está \
         copiada."
        "Inserisci questa chiave in un'app di autenticazione e poi il suo codice qui:\n{}\nÈ già \
         copiata."
        "Introduz esta chave numa app de autenticação e depois o código aqui:\n{}\nJá está \
         copiada."
        "Voer deze sleutel in een authenticator-app in en daarna de code hier:\n{}\nHij is al \
         gekopieerd."
        "Bu anahtarı bir doğrulama uygulamasına gir, sonra kodunu buraya yaz:\n{}\nZaten \
         kopyalandı.";
    Last30Days:
        "Last 30 Days" "آخر 30 يومًا" "Последние 30 дней" "Останні 30 днів" "Ostatnie 30 dni"
        "Letzte 30 Tage" "30 derniers jours" "Últimos 30 días" "Ultimi 30 giorni"
        "Últimos 30 dias" "Laatste 30 dagen" "Son 30 Gün";
    Leave:
        "Don't Take Part Anymore" "الانسحاب" "Больше не участвовать" "Більше не брати участі"
        "Zrezygnuj" "Nicht mehr mitmachen" "Ne plus participer" "Dejar de participar"
        "Non partecipare più" "Deixar de participar" "Niet meer meedoen" "Ayrıl";
    Left:
        "{} left" "بقي {}" "осталось: {}" "залишилося: {}" "zostało: {}" "noch {}"
        "{} restants" "quedan {}" "{} rimasti" "restam {}" "nog {}" "{} kaldı";
    LooksOdd:
        "under review" "قيد المراجعة" "на проверке" "на перевірці" "sprawdzane" "wird geprüft"
        "en cours d'examen" "en revisión" "in verifica" "em análise" "wordt gecontroleerd"
        "inceleniyor";
    Maintenance:
        "Maintenance. New results are sent later." "صيانة. تُرسل النتائج الجديدة لاحقًا."
        "Техработы. Новые результаты отправятся позже."
        "Техроботи. Нові результати надішлються пізніше."
        "Konserwacja. Nowe wyniki zostaną wysłane później."
        "Wartung. Neue Ergebnisse werden später gesendet."
        "Maintenance. Les nouveaux résultats seront envoyés plus tard."
        "Mantenimiento. Los nuevos resultados se enviarán después."
        "Manutenzione. I nuovi risultati verranno inviati più tardi."
        "Manutenção. Os novos resultados serão enviados depois."
        "Onderhoud. Nieuwe resultaten worden later verzonden."
        "Bakım. Yeni sonuçlar sonra gönderilir.";
    Members:
        "Members" "الأعضاء" "Участники" "Учасники" "Członkowie" "Mitglieder" "Membres"
        "Miembros" "Membri" "Membros" "Leden" "Üyeler";
    MemberSince:
        "Member since {}" "عضو منذ {}" "Участник с {}" "Учасник з {}" "Członek od {}"
        "Mitglied seit {}" "Membre depuis le {}" "Miembro desde {}" "Membro dal {}"
        "Membro desde {}" "Lid sinds {}" "Üyelik: {}";
    Mine:
        "Mine" "ألعابي" "Мои" "Мої" "Moje" "Meine" "Les miens" "Míos" "Miei" "Meus" "Mijn"
        "Benim";
    Minutes:
        "{} min ago" "قبل {} دقيقة" "{} мин назад" "{} хв тому" "{} min temu" "vor {} Min."
        "il y a {} min" "hace {} min" "{} min fa" "há {} min" "{} min geleden" "{} dk önce";
    Mismatch:
        "The two passwords aren't the same." "كلمتا المرور غير متطابقتين."
        "Пароли не совпадают." "Паролі не збігаються." "Hasła nie są takie same."
        "Die Passwörter stimmen nicht überein." "Les mots de passe sont différents."
        "Las contraseñas no coinciden." "Le password non coincidono."
        "As palavras-passe não coincidem." "De wachtwoorden zijn niet gelijk."
        "Parolalar aynı değil.";
    Missing:
        "Please fill in: {}" "يرجى تعبئة: {}" "Заполните: {}" "Заповніть: {}" "Uzupełnij: {}"
        "Bitte ausfüllen: {}" "À remplir : {}" "Rellena: {}" "Compila: {}" "Preenche: {}"
        "Vul in: {}" "Lütfen doldur: {}";
    Month:
        "Month" "شهر" "Месяц" "Місяць" "Miesiąc" "Monat" "Mois" "Mes" "Mese" "Mês" "Maand" "Ay";
    More:
        "More" "المزيد" "Ещё" "Більше" "Więcej" "Mehr" "Plus" "Más" "Altro" "Mais" "Meer"
        "Diğer";
    MoreAboutIt:
        "More about It" "تفاصيل أكثر" "Подробнее" "Докладніше" "Więcej informacji" "Mehr dazu"
        "Plus de détails" "Más detalles" "Altri dettagli" "Mais pormenores" "Meer erover"
        "Ayrıntılar";
    MostPlayed:
        "Most Played" "الأكثر لعبًا" "Самые популярные игры" "Найпопулярніші ігри"
        "Najczęściej grane" "Am meisten gespielt" "Les plus joués" "Los más jugados"
        "I più giocati" "Mais jogados" "Meest gespeeld" "En Çok Oynananlar";
    Muted:
        "No Posts and Comments" "منع النشر والتعليق" "Запрет постов и комментариев"
        "Заборона дописів і коментарів" "Zakaz postów i komentarzy"
        "Keine Beiträge und Kommentare" "Publications et commentaires interdits"
        "Sin publicaciones ni comentarios" "Niente post e commenti"
        "Sem publicações nem comentários" "Geen berichten en reacties"
        "Gönderi ve Yorum Yasağı";
    MyProfile:
        "My Profile" "ملفي الشخصي" "Мой профиль" "Мій профіль" "Mój profil" "Mein Profil"
        "Mon profil" "Mi perfil" "Il mio profilo" "O meu perfil" "Mijn profiel" "Profilim";
    Name: "Name" "الاسم" "Имя" "Ім'я" "Nazwa" "Name" "Nom" "Nombre" "Nome" "Nome" "Naam" "Ad";
    NameRemoved:
        "Your name was replaced" "استُبدل اسمك" "Ваше имя заменено" "Ваше ім'я замінено"
        "Zmieniono Twoją nazwę" "Dein Name wurde ersetzt" "Votre nom a été remplacé"
        "Se reemplazó tu nombre" "Il tuo nome è stato sostituito" "O teu nome foi substituído"
        "Je naam is vervangen" "Adın değiştirildi";
    NameTaken:
        "This name is taken." "هذا الاسم مستخدم." "Это имя занято." "Це ім'я зайняте."
        "Ta nazwa jest zajęta." "Dieser Name ist vergeben." "Ce nom est déjà pris."
        "Este nombre ya está en uso." "Questo nome è già in uso." "Este nome já está em uso."
        "Deze naam is al bezet." "Bu ad alınmış.";
    NeedsInvitation:
        "New members need an invitation. Ask someone from the team for one."
        "يحتاج الأعضاء الجدد إلى دعوة. اطلبها من أحد أفراد الفريق."
        "Новым участникам нужно приглашение. Попросите его у команды."
        "Новим учасникам потрібне запрошення. Попросіть його в команди."
        "Nowi członkowie potrzebują zaproszenia. Poproś o nie kogoś z zespołu."
        "Neue Mitglieder brauchen eine Einladung. Frag jemanden aus dem Team."
        "Les nouveaux membres ont besoin d'une invitation. Demandez-la à l'équipe."
        "Los nuevos miembros necesitan una invitación. Pídesela al equipo."
        "I nuovi membri hanno bisogno di un invito. Chiedilo al team."
        "Os novos membros precisam de um convite. Pede-o à equipa."
        "Nieuwe leden hebben een uitnodiging nodig. Vraag het team erom."
        "Yeni üyelerin davete ihtiyacı var. Ekipten birinden iste.";
    NeedsTwoFactors:
        "Your role needs two-factor authentication. Turn it on under Security."
        "يتطلب دورك المصادقة الثنائية. فعّلها من «الأمان»."
        "Для вашей роли нужна двухфакторная защита. Включите её в разделе «Безопасность»."
        "Для вашої ролі потрібен двофакторний захист. Увімкніть його в розділі «Безпека»."
        "Twoja rola wymaga weryfikacji dwuetapowej. Włącz ją w sekcji Bezpieczeństwo."
        "Deine Rolle braucht die Zwei-Faktor-Authentifizierung. Schalte sie unter „Sicherheit“ \
         ein."
        "Votre rôle exige l'authentification à deux facteurs. Activez-la dans « Sécurité »."
        "Tu función necesita la verificación en dos pasos. Actívala en «Seguridad»."
        "Il tuo ruolo richiede l'autenticazione a due fattori. Attivala in “Sicurezza”."
        "A tua função precisa da autenticação de dois fatores. Ativa-a em “Segurança”."
        "Je rol vereist tweestapsverificatie. Zet die aan bij ‘Beveiliging’."
        "Rolün iki aşamalı doğrulama gerektiriyor. “Güvenlik” bölümünden aç.";
    New:
        "New" "جديد" "Новые" "Нові" "Nowe" "Neu" "Récents" "Nuevo" "Nuovi" "Novas" "Nieuw"
        "Yeni";
    NewAccount:
        "New Account" "حساب جديد" "Новый аккаунт" "Новий обліковий запис" "Nowe konto"
        "Neues Konto" "Nouveau compte" "Cuenta nueva" "Nuovo account" "Nova conta"
        "Nieuw account" "Yeni Hesap";
    NewBadge:
        "You got a badge" "حصلت على شارة" "Вы получили значок" "Ви отримали значок"
        "Masz nową odznakę" "Du hast ein Abzeichen bekommen" "Vous avez reçu un badge"
        "Has recibido una insignia" "Hai ricevuto un distintivo" "Recebeste um distintivo"
        "Je hebt een badge gekregen" "Bir rozet kazandın";
    NewChallenge:
        "New Challenge" "تحدٍّ جديد" "Новое испытание" "Нове випробування" "Nowe wyzwanie"
        "Neue Herausforderung" "Nouveau défi" "Nuevo desafío" "Nuova sfida" "Novo desafio"
        "Nieuwe uitdaging" "Yeni Meydan Okuma";
    NewCodes:
        "New Recovery Codes" "رموز استرداد جديدة" "Новые коды восстановления"
        "Нові коди відновлення" "Nowe kody odzyskiwania" "Neue Wiederherstellungscodes"
        "Nouveaux codes de récupération" "Nuevos códigos de recuperación"
        "Nuovi codici di recupero" "Novos códigos de recuperação" "Nieuwe herstelcodes"
        "Yeni Kurtarma Kodları";
    NewestAchievements:
        "Newest Achievements" "أحدث الإنجازات" "Последние достижения" "Останні досягнення"
        "Najnowsze osiągnięcia" "Neueste Erfolge" "Derniers succès" "Logros más recientes"
        "Ultimi obiettivi" "Conquistas mais recentes" "Nieuwste prestaties" "En Yeni Başarılar";
    NewPassword:
        "New Password" "كلمة مرور جديدة" "Новый пароль" "Новий пароль" "Nowe hasło"
        "Neues Passwort" "Nouveau mot de passe" "Nueva contraseña" "Nuova password"
        "Nova palavra-passe" "Nieuw wachtwoord" "Yeni Parola";
    NewPost:
        "New Post" "منشور جديد" "Новый пост" "Новий допис" "Nowy post" "Neuer Beitrag"
        "Nouvelle publication" "Nueva publicación" "Nuovo post" "Nova publicação"
        "Nieuw bericht" "Yeni Gönderi";
    News:
        "News" "الأخبار" "Новости" "Новини" "Nowości" "Neuigkeiten" "Actualités" "Novedades"
        "Novità" "Novidades" "Nieuws" "Haberler";
    Nobody:
        "Nobody yet" "لا أحد بعد" "Пока никого" "Поки нікого" "Jeszcze nikogo" "Noch niemand"
        "Personne pour l'instant" "Nadie aún" "Ancora nessuno" "Ainda ninguém" "Nog niemand"
        "Henüz kimse yok";
    NobodyFollowed:
        "Nobody yet. Tap “Follow” on someone's profile."
        "لا أحد بعد. اضغط «متابعة» في ملف أحد الأعضاء."
        "Пока никого. Нажмите «Подписаться» в чьём-нибудь профиле."
        "Поки нікого. Натисніть «Підписатися» в чиємусь профілі."
        "Jeszcze nikogo. Dotknij „Obserwuj” na czyimś profilu."
        "Noch niemand. Tippe auf einem Profil auf „Folgen“."
        "Personne pour l'instant. Touchez « Suivre » sur un profil."
        "Nadie aún. Toca «Seguir» en un perfil." "Ancora nessuno. Tocca “Segui” su un profilo."
        "Ainda ninguém. Toca em “Seguir” num perfil."
        "Nog niemand. Tik op ‘Volg’ bij een profiel."
        "Henüz kimse yok. Bir profilde “Takip Et”e dokun.";
    NoChallenges:
        "No challenges yet. You can start one on the page of a game."
        "لا تحديات بعد. يمكنك بدء تحدٍّ من صفحة لعبة."
        "Испытаний пока нет. Начните своё на странице игры."
        "Випробувань ще немає. Почніть своє на сторінці гри."
        "Brak wyzwań. Możesz zacząć jedno na stronie gry."
        "Noch keine Herausforderungen. Du kannst auf der Seite eines Spiels eine beginnen."
        "Pas encore de défis. Lancez-en un depuis la page d'un jeu."
        "Aún no hay desafíos. Puedes empezar uno en la página de un juego."
        "Ancora nessuna sfida. Puoi iniziarne una dalla pagina di un gioco."
        "Ainda sem desafios. Podes começar um na página de um jogo."
        "Nog geen uitdagingen. Begin er een op de pagina van een spel."
        "Henüz meydan okuma yok. Bir oyunun sayfasından başlatabilirsin.";
    NoCollection:
        "Achievements appear here as soon as a game with achievements is started."
        "تظهر الإنجازات هنا عند تشغيل لعبة تحتوي على إنجازات."
        "Достижения появятся здесь, как только вы запустите игру с достижениями."
        "Досягнення з'являться тут, щойно ви запустите гру з досягненнями."
        "Osiągnięcia pojawią się tu po uruchomieniu gry, która je ma."
        "Erfolge erscheinen hier, sobald ein Spiel mit Erfolgen gestartet wird."
        "Les succès apparaissent ici dès qu'un jeu qui en a est lancé."
        "Los logros aparecen aquí al iniciar un juego que los tenga."
        "Gli obiettivi compaiono qui quando avvii un gioco che ne ha."
        "As conquistas aparecem aqui quando inicias um jogo que as tenha."
        "Prestaties verschijnen hier zodra je een spel met prestaties start."
        "Başarısı olan bir oyun başlatıldığında başarılar burada görünür.";
    NoComments:
        "No comments yet" "لا تعليقات بعد" "Комментариев пока нет" "Коментарів ще немає"
        "Brak komentarzy" "Noch keine Kommentare" "Pas encore de commentaires"
        "Aún no hay comentarios" "Ancora nessun commento" "Ainda sem comentários"
        "Nog geen reacties" "Henüz yorum yok";
    NoDecisions:
        "None. Everything is fine." "لا شيء. كل شيء على ما يرام." "Их нет. Всё в порядке."
        "Їх немає. Усе гаразд." "Brak. Wszystko w porządku." "Keine. Alles ist in Ordnung."
        "Aucune. Tout va bien." "Ninguna. Todo está bien." "Nessuna. Va tutto bene."
        "Nenhuma. Está tudo bem." "Geen. Alles is in orde." "Yok. Her şey yolunda.";
    NoEnd:
        "Without an end" "دون نهاية" "Бессрочно" "Безстроково" "Bezterminowo" "Ohne Ende"
        "Sans fin" "Sin fin" "Senza scadenza" "Sem fim" "Zonder einde" "Süresiz";
    NoFollowedPosts:
        "Nothing yet. Posts of members whom you follow appear here."
        "لا شيء بعد. تظهر هنا منشورات من تتابعهم."
        "Пока пусто. Здесь появятся посты тех, на кого вы подписаны."
        "Поки порожньо. Тут з'являться дописи тих, на кого ви підписані."
        "Jeszcze nic. Tu pojawią się posty osób, które obserwujesz."
        "Noch nichts. Hier erscheinen Beiträge von Mitgliedern, denen du folgst."
        "Rien pour l'instant. Les publications des membres que vous suivez apparaissent ici."
        "Nada aún. Aquí aparecen las publicaciones de quienes sigues."
        "Ancora niente. Qui compaiono i post dei membri che segui."
        "Ainda nada. Aqui aparecem as publicações de quem segues."
        "Nog niets. Hier verschijnen berichten van leden die je volgt."
        "Henüz yok. Takip ettiklerinin gönderileri burada görünür.";
    NoGame:
        "No Game" "بلا لعبة" "Без игры" "Без гри" "Bez gry" "Kein Spiel" "Aucun jeu"
        "Ningún juego" "Nessun gioco" "Nenhum jogo" "Geen spel" "Oyun Yok";
    NoPhoto:
        "This file isn't a picture that can be opened." "هذا الملف ليس صورة يمكن فتحها."
        "Этот файл не удалось открыть как картинку."
        "Цей файл не вдалося відкрити як зображення."
        "Tego pliku nie można otworzyć jako obrazu."
        "Diese Datei ist kein Bild, das geöffnet werden kann."
        "Ce fichier n'est pas une image lisible."
        "Este archivo no es una imagen que se pueda abrir."
        "Questo file non è un'immagine apribile."
        "Este ficheiro não é uma imagem que se possa abrir."
        "Dit bestand is geen afbeelding die geopend kan worden."
        "Bu dosya açılabilen bir resim değil.";
    NoPosts:
        "No posts yet. Write the first one!" "لا منشورات بعد. اكتب الأول!"
        "Постов пока нет. Напишите первый!" "Дописів ще немає. Напишіть перший!"
        "Brak postów. Napisz pierwszy!" "Noch keine Beiträge. Schreib den ersten!"
        "Pas encore de publications. Écrivez la première !"
        "Aún no hay publicaciones. ¡Escribe la primera!" "Ancora nessun post. Scrivi il primo!"
        "Ainda sem publicações. Escreve a primeira!" "Nog geen berichten. Schrijf het eerste!"
        "Henüz gönderi yok. İlkini sen yaz!";
    NoServer:
        "This build has no achievement server yet. Achievements are kept on this device."
        "لا يوجد خادم إنجازات في هذا الإصدار بعد. تُحفظ الإنجازات على هذا الجهاز."
        "В этой сборке ещё нет сервера достижений. Достижения хранятся на этом устройстве."
        "У цій збірці ще немає сервера досягнень. Досягнення зберігаються на цьому пристрої."
        "Ta wersja nie ma jeszcze serwera osiągnięć. Osiągnięcia są zapisywane na tym \
         urządzeniu."
        "Diese Version hat noch keinen Erfolge-Server. Erfolge bleiben auf diesem Gerät \
         gespeichert."
        "Cette version n'a pas encore de serveur de succès. Les succès sont conservés sur cet \
         appareil."
        "Esta versión aún no tiene servidor de logros. Los logros se guardan en este \
         dispositivo."
        "Questa versione non ha ancora un server per gli obiettivi. Gli obiettivi restano su \
         questo dispositivo."
        "Esta versão ainda não tem servidor de conquistas. As conquistas ficam neste \
         dispositivo."
        "Deze versie heeft nog geen prestatieserver. Prestaties worden op dit apparaat bewaard."
        "Bu sürümde henüz başarı sunucusu yok. Başarılar bu cihazda saklanır.";
    NoSocial:
        "No Social Features" "منع الميزات الاجتماعية" "Запрет общения" "Заборона спілкування"
        "Bez funkcji społecznych" "Keine sozialen Funktionen" "Fonctions sociales interdites"
        "Sin funciones sociales" "Niente funzioni sociali" "Sem funções sociais"
        "Geen sociale functies" "Sosyal Özellikler Yasak";
    NotConnected:
        "Not connected" "غير مرتبط" "Не подключён" "Не під'єднано" "Niepołączony"
        "Nicht verbunden" "Non associé" "Sin conectar" "Non collegato" "Não ligado"
        "Niet gekoppeld" "Bağlı değil";
    NothingWritten:
        "Nothing written yet" "لم يُكتب شيء بعد" "Пока ничего не написано"
        "Поки нічого не написано" "Jeszcze nic nie napisano" "Noch nichts geschrieben"
        "Rien d'écrit pour l'instant" "Aún no ha escrito nada" "Ancora nessun testo"
        "Ainda nada escrito" "Nog niets geschreven" "Henüz bir şey yazılmadı";
    NotInDatabase:
        "The texts of this game's achievements are still being collected."
        "ما زالت نصوص إنجازات هذه اللعبة قيد الجمع."
        "Тексты достижений этой игры ещё собираются."
        "Тексти досягнень цієї гри ще збираються."
        "Opisy osiągnięć tej gry są jeszcze zbierane."
        "Die Texte der Erfolge dieses Spiels werden noch gesammelt."
        "Les textes des succès de ce jeu sont en cours de collecte."
        "Los textos de los logros de este juego aún se están recopilando."
        "I testi degli obiettivi di questo gioco sono ancora in raccolta."
        "Os textos das conquistas deste jogo ainda estão a ser recolhidos."
        "De teksten van de prestaties van dit spel worden nog verzameld."
        "Bu oyunun başarı metinleri hâlâ toplanıyor.";
    NotRanked:
        "Not in Leaderboards" "خارج لوحات الصدارة" "Без таблиц лидеров" "Без таблиць лідерів"
        "Bez rankingów" "Nicht in Bestenlisten" "Exclu des classements"
        "Fuera de las clasificaciones" "Fuori dalle classifiche" "Fora das classificações"
        "Niet in ranglijsten" "Sıralama Dışı";
    NotReadYet:
        "Nobody has read it yet" "لم يقرأه أحد بعد" "Ещё не прочитано" "Ще не прочитано"
        "Jeszcze nieprzeczytane" "Noch nicht gelesen" "Pas encore lu" "Aún sin leer"
        "Non ancora letto" "Ainda não lido" "Nog niet gelezen" "Henüz okunmadı";
    NotSignedIn:
        "Not signed in" "لم يتم تسجيل الدخول" "Вход не выполнен" "Вхід не виконано"
        "Niezalogowany" "Nicht angemeldet" "Non connecté" "Sin iniciar sesión"
        "Accesso non effettuato" "Sessão não iniciada" "Niet ingelogd" "Giriş yapılmadı";
    Now:
        "now" "الآن" "сейчас" "щойно" "teraz" "jetzt" "maintenant" "ahora" "ora" "agora" "nu"
        "şimdi";
    OneDay:
        "One Day" "يوم واحد" "Один день" "Один день" "Jeden dzień" "Ein Tag" "Un jour" "Un día"
        "Un giorno" "Um dia" "Eén dag" "Bir Gün";
    OneWeek:
        "One Week" "أسبوع واحد" "Одна неделя" "Один тиждень" "Jeden tydzień" "Eine Woche"
        "Une semaine" "Una semana" "Una settimana" "Uma semana" "Eén week" "Bir Hafta";
    Online:
        "Online" "متصل" "В сети" "У мережі" "Online" "Online" "En ligne" "En línea" "Online"
        "Online" "Online" "Çevrimiçi";
    OnlyFollowed:
        "Only Those I Follow" "من أتابعهم فقط" "Только мои подписки" "Лише мої підписки"
        "Tylko obserwowani" "Nur wem ich folge" "Seulement mes abonnements"
        "Solo a quienes sigo" "Solo chi seguo" "Só quem sigo" "Alleen wie ik volg"
        "Yalnızca Takip Ettiklerim";
    OnlySeen:
        "Only Seen by the Server" "ما شهده الخادم فقط" "Только подтверждённые сервером"
        "Лише підтверджені сервером" "Tylko widziane przez serwer" "Nur vom Server gesehene"
        "Seulement vus par le serveur" "Solo vistos por el servidor" "Solo visti dal server"
        "Só vistos pelo servidor" "Alleen door de server gezien"
        "Yalnızca Sunucunun Gördükleri";
    OpenGitHub:
        "Open GitHub" "فتح GitHub" "Открыть GitHub" "Відкрити GitHub" "Otwórz GitHub"
        "GitHub öffnen" "Ouvrir GitHub" "Abrir GitHub" "Apri GitHub" "Abrir GitHub"
        "GitHub openen" "GitHub'ı Aç";
    OptionalText:
        "Text (optional)" "النص (اختياري)" "Текст (необязательно)" "Текст (необов'язково)"
        "Tekst (opcjonalnie)" "Text (freiwillig)" "Texte (facultatif)" "Texto (opcional)"
        "Testo (facoltativo)" "Texto (opcional)" "Tekst (optioneel)" "Metin (isteğe bağlı)";
    OtherReason:
        "Something else" "سبب آخر" "Другое" "Інше" "Coś innego" "Etwas anderes" "Autre chose"
        "Otra cosa" "Altro" "Outra coisa" "Iets anders" "Başka bir şey";
    Over:
        "Over" "انتهى" "Завершено" "Завершено" "Zakończone" "Vorbei" "Terminé" "Terminado"
        "Finito" "Terminado" "Voorbij" "Bitti";
    Password:
        "Password" "كلمة المرور" "Пароль" "Пароль" "Hasło" "Passwort" "Mot de passe"
        "Contraseña" "Password" "Palavra-passe" "Wachtwoord" "Parola";
    PasswordChanged:
        "The password is changed." "تم تغيير كلمة المرور." "Пароль изменён." "Пароль змінено."
        "Hasło zostało zmienione." "Das Passwort ist geändert." "Le mot de passe est modifié."
        "La contraseña se ha cambiado." "La password è stata cambiata."
        "A palavra-passe foi alterada." "Het wachtwoord is gewijzigd." "Parola değiştirildi.";
    PasswordNote:
        "At least 10 characters. Your password never leaves this device."
        "10 أحرف على الأقل. لا تغادر كلمة المرور هذا الجهاز أبدًا."
        "Не меньше 10 символов. Пароль никогда не покидает это устройство."
        "Щонайменше 10 символів. Пароль ніколи не залишає цей пристрій."
        "Co najmniej 10 znaków. Hasło nigdy nie opuszcza tego urządzenia."
        "Mindestens 10 Zeichen. Dein Passwort verlässt dieses Gerät nie."
        "Au moins 10 caractères. Votre mot de passe ne quitte jamais cet appareil."
        "Al menos 10 caracteres. Tu contraseña nunca sale de este dispositivo."
        "Almeno 10 caratteri. La password non lascia mai questo dispositivo."
        "Pelo menos 10 caracteres. A palavra-passe nunca sai deste dispositivo."
        "Minstens 10 tekens. Je wachtwoord verlaat dit apparaat nooit."
        "En az 10 karakter. Parolan bu cihazdan asla çıkmaz.";
    Picture:
        "Picture" "الصورة" "Картинка профиля" "Зображення профілю" "Zdjęcie" "Bild" "Photo"
        "Imagen" "Immagine" "Imagem" "Foto" "Resim";
    PictureOfGame:
        "Picture of the Game" "صورة من اللعبة" "Снимок игры" "Знімок гри" "Zrzut z gry"
        "Bild aus dem Spiel" "Image du jeu" "Imagen del juego" "Immagine del gioco"
        "Imagem do jogo" "Afbeelding van het spel" "Oyundan Görüntü";
    PictureRemoved:
        "Your picture was removed" "أُزيلت صورتك" "Ваша картинка удалена"
        "Ваше зображення видалено" "Usunięto Twoje zdjęcie" "Dein Bild wurde entfernt"
        "Votre photo a été retirée" "Se eliminó tu imagen" "La tua immagine è stata rimossa"
        "A tua imagem foi removida" "Je foto is verwijderd" "Resmin kaldırıldı";
    PlayedLast:
        "Played Last" "آخر لعبة" "Последняя игра" "Остання гра" "Ostatnio grane"
        "Zuletzt gespielt" "Dernier jeu" "Último juego" "Ultimo gioco" "Último jogo"
        "Laatst gespeeld" "Son Oynanan";
    PlayingNow:
        "Playing Now" "يلعبون الآن" "Играют сейчас" "Грають зараз" "Grają teraz"
        "Spielen gerade" "Jouent en ce moment" "Jugando ahora" "Stanno giocando"
        "A jogar agora" "Spelen nu" "Şu An Oynayan";
    Plays:
        "Plays {}" "يلعب {}" "Играет в {}" "Грає в {}" "Gra w {}" "Spielt {}" "Joue à {}"
        "Juega a {}" "Gioca a {}" "Joga {}" "Speelt {}" "Oynuyor: {}";
    Post:
        "Post" "منشور" "Пост" "Допис" "Post" "Beitrag" "Publication" "Publicación" "Post"
        "Publicação" "Bericht" "Gönderi";
    Privacy:
        "Privacy" "الخصوصية" "Конфиденциальность" "Конфіденційність" "Prywatność"
        "Privatsphäre" "Confidentialité" "Privacidad" "Privacy" "Privacidade" "Privacy"
        "Gizlilik";
    PrivacyAchievements:
        "Show Achievements" "إظهار الإنجازات" "Показывать достижения" "Показувати досягнення"
        "Pokazuj osiągnięcia" "Erfolge zeigen" "Afficher les succès" "Mostrar logros"
        "Mostra obiettivi" "Mostrar conquistas" "Toon prestaties" "Başarıları Göster";
    PrivacyNote:
        "Turned off means that only you see it. A name always stays visible next to posts and \
         results."
        "الإيقاف يعني أنك وحدك تراه. يبقى الاسم ظاهرًا بجانب المنشورات والنتائج."
        "Выключено — видите только вы. Имя всегда видно рядом с постами и результатами."
        "Вимкнено — бачите лише ви. Ім'я завжди видно поруч із дописами та результатами."
        "Wyłączone oznacza, że widzisz to tylko Ty. Nazwa jest zawsze widoczna przy postach i \
         wynikach."
        "Ausgeschaltet heißt, dass nur du es siehst. Der Name bleibt neben Beiträgen und \
         Ergebnissen immer sichtbar."
        "Désactivé : vous seul le voyez. Le nom reste visible à côté des publications et des \
         résultats."
        "Desactivado significa que solo tú lo ves. El nombre siempre se ve junto a \
         publicaciones y resultados."
        "Disattivato significa che lo vedi solo tu. Il nome resta visibile accanto a post e \
         risultati."
        "Desligado significa que só tu vês. O nome fica sempre visível junto a publicações e \
         resultados."
        "Uit betekent dat alleen jij het ziet. De naam blijft zichtbaar bij berichten en \
         resultaten."
        "Kapalıysa yalnızca sen görürsün. Ad, gönderi ve sonuçların yanında hep görünür.";
    PrivacyPresence:
        "Show When I'm Online" "إظهار اتصالي" "Показывать, когда я в сети"
        "Показувати, коли я в мережі" "Pokazuj, kiedy jestem online"
        "Zeigen, wann ich online bin" "Montrer quand je suis en ligne"
        "Mostrar cuándo estoy en línea" "Mostra quando sono online"
        "Mostrar quando estou online" "Toon wanneer ik online ben" "Çevrimiçi Olduğumu Göster";
    PrivacyProfile:
        "Show Profile" "إظهار الملف الشخصي" "Показывать профиль" "Показувати профіль"
        "Pokazuj profil" "Profil zeigen" "Afficher le profil" "Mostrar perfil" "Mostra profilo"
        "Mostrar perfil" "Toon profiel" "Profili Göster";
    PrivacyStatistics:
        "Show Play Time" "إظهار وقت اللعب" "Показывать время в играх" "Показувати час у грі"
        "Pokazuj czas gry" "Spielzeit zeigen" "Afficher le temps de jeu"
        "Mostrar tiempo de juego" "Mostra tempo di gioco" "Mostrar tempo de jogo"
        "Toon speeltijd" "Oyun Süresini Göster";
    PrivateProfile:
        "This profile is private." "هذا الملف خاص." "Этот профиль скрыт."
        "Цей профіль приховано." "Ten profil jest prywatny." "Dieses Profil ist privat."
        "Ce profil est privé." "Este perfil es privado." "Questo profilo è privato."
        "Este perfil é privado." "Dit profiel is privé." "Bu profil gizli.";
    ProfileNote:
        "Name: 3 to 24 characters (A–Z a–z 0–9 . - _)"
        "الاسم: من 3 إلى 24 رمزًا (A–Z a–z 0–9 . - _)"
        "Имя: от 3 до 24 символов (A–Z a–z 0–9 . - _)"
        "Ім'я: від 3 до 24 символів (A–Z a–z 0–9 . - _)"
        "Nazwa: od 3 do 24 znaków (A–Z a–z 0–9 . - _)"
        "Name: 3 bis 24 Zeichen (A–Z a–z 0–9 . - _)"
        "Nom : 3 à 24 caractères (A–Z a–z 0–9 . - _)"
        "Nombre: de 3 a 24 caracteres (A–Z a–z 0–9 . - _)"
        "Nome: da 3 a 24 caratteri (A–Z a–z 0–9 . - _)"
        "Nome: de 3 a 24 caracteres (A–Z a–z 0–9 . - _)"
        "Naam: 3 tot 24 tekens (A–Z a–z 0–9 . - _)" "Ad: 3–24 karakter (A–Z a–z 0–9 . - _)";
    Rank:
        "Rank" "الترتيب" "Место" "Місце" "Miejsce" "Platz" "Rang" "Puesto" "Posizione" "Lugar"
        "Plaats" "Sıra";
    Rare:
        "Rare" "نادرة" "Редкие" "Рідкісні" "Rzadkie" "Selten" "Rares" "Raros" "Rari" "Raras"
        "Zeldzaam" "Nadir";
    RarestAchievements:
        "Rarest Achievements" "أندر الإنجازات" "Самые редкие достижения"
        "Найрідкісніші досягнення" "Najrzadsze osiągnięcia" "Seltenste Erfolge"
        "Succès les plus rares" "Logros más raros" "Obiettivi più rari" "Conquistas mais raras"
        "Zeldzaamste prestaties" "En Nadir Başarılar";
    Reason:
        "Reason" "السبب" "Причина" "Причина" "Powód" "Grund" "Raison" "Motivo" "Motivo"
        "Motivo" "Reden" "Neden";
    RecoverNote:
        "With a recovery code you can choose a new password. If you have none, use GitHub or \
         ask an administrator."
        "يمكنك اختيار كلمة مرور جديدة برمز استرداد. إن لم يكن لديك رمز فاستخدم GitHub أو اسأل \
         مسؤولًا."
        "С кодом восстановления можно задать новый пароль. Если кода нет, войдите через GitHub \
         или обратитесь к администратору."
        "З кодом відновлення можна задати новий пароль. Якщо коду немає, увійдіть через GitHub \
         або зверніться до адміністратора."
        "Z kodem odzyskiwania ustawisz nowe hasło. Jeśli go nie masz, użyj GitHub albo zapytaj \
         administratora."
        "Mit einem Wiederherstellungscode kannst du ein neues Passwort wählen. Hast du keinen, \
         nimm GitHub oder frag einen Administrator."
        "Avec un code de récupération, vous pouvez choisir un nouveau mot de passe. Sinon, \
         utilisez GitHub ou demandez à un administrateur."
        "Con un código de recuperación puedes elegir otra contraseña. Si no tienes, usa GitHub \
         o pregunta a un administrador."
        "Con un codice di recupero puoi scegliere una nuova password. Se non ne hai, usa GitHub \
         o chiedi a un amministratore."
        "Com um código de recuperação podes escolher outra palavra-passe. Se não tens, usa o \
         GitHub ou pede a um administrador."
        "Met een herstelcode kun je een nieuw wachtwoord kiezen. Heb je er geen, gebruik GitHub \
         of vraag een beheerder."
        "Kurtarma koduyla yeni bir parola seçebilirsin. Kodun yoksa GitHub'ı kullan veya bir \
         yöneticiye sor.";
    RemovePicture:
        "Remove Picture" "إزالة الصورة" "Удалить картинку" "Видалити зображення" "Usuń obraz"
        "Bild entfernen" "Retirer l'image" "Quitar imagen" "Rimuovi immagine" "Remover imagem"
        "Afbeelding verwijderen" "Resmi Kaldır";
    Report:
        "Report" "إبلاغ" "Пожаловаться" "Поскаржитися" "Zgłoś" "Melden" "Signaler" "Denunciar"
        "Segnala" "Denunciar" "Rapporteren" "Şikâyet Et";
    ReportDismissed:
        "Someone looked at it and found nothing wrong." "راجعه أحد الفريق ولم يجد خطأ."
        "Мы проверили и не нашли нарушений." "Ми перевірили й не знайшли порушень."
        "Sprawdziliśmy to i nic złego nie znaleźliśmy."
        "Jemand hat es geprüft und nichts gefunden." "Vérifié : aucun problème trouvé."
        "Lo revisamos y no encontramos nada malo." "Abbiamo controllato e va tutto bene."
        "Verificámos e não encontrámos nada de errado."
        "Iemand heeft het bekeken en niets verkeerds gevonden."
        "İnceledik, bir sorun bulamadık.";
    ReportHelped:
        "Thank you, it helped." "شكرًا، لقد ساعدتنا." "Спасибо, это помогло."
        "Дякуємо, це допомогло." "Dziękujemy, to pomogło." "Danke, das hat geholfen."
        "Merci, cela a aidé." "Gracias, ha ayudado." "Grazie, è stato utile."
        "Obrigado, ajudou." "Bedankt, dat hielp." "Teşekkürler, yardımcı oldu.";
    ReportNote:
        "Only the team sees who reported something." "الفريق وحده يرى صاحب البلاغ."
        "Кто пожаловался, видит только команда." "Хто поскаржився, бачить лише команда."
        "Tylko zespół widzi, kto coś zgłosił." "Nur das Team sieht, wer etwas gemeldet hat."
        "Seule l'équipe voit qui a signalé." "Solo el equipo ve quién denuncia."
        "Solo il team vede chi segnala." "Só a equipa vê quem denunciou."
        "Alleen het team ziet wie iets meldt." "Kimin şikâyet ettiğini yalnızca ekip görür.";
    ReportSent:
        "Someone from the team will look at it." "سينظر فيه أحد أفراد الفريق."
        "Кто-нибудь из команды это проверит." "Хтось із команди це перевірить."
        "Ktoś z zespołu to sprawdzi." "Jemand aus dem Team sieht es sich an."
        "Quelqu'un de l'équipe va regarder." "Alguien del equipo lo revisará."
        "Qualcuno del team lo esaminerà." "Alguém da equipa vai ver."
        "Iemand van het team kijkt ernaar." "Ekipten biri inceleyecek.";
    ResultRemoved:
        "A result was removed" "أُزيلت نتيجة" "Результат удалён" "Результат видалено"
        "Usunięto wynik" "Ein Ergebnis wurde entfernt" "Un résultat a été retiré"
        "Se eliminó un resultado" "Un risultato è stato rimosso" "Um resultado foi removido"
        "Een resultaat is verwijderd" "Bir sonuç kaldırıldı";
    Results:
        "Results" "النتائج" "Результаты" "Результати" "Wyniki" "Ergebnisse" "Résultats"
        "Resultados" "Risultati" "Resultados" "Resultaten" "Sonuçlar";
    ResultsNote:
        "Results come from the devices of the players. The server checks whether they are \
         possible."
        "تأتي النتائج من أجهزة اللاعبين. يتحقق الخادم من إمكانيتها."
        "Результаты приходят с устройств игроков. Сервер проверяет, возможны ли они."
        "Результати надходять із пристроїв гравців. Сервер перевіряє, чи вони можливі."
        "Wyniki pochodzą z urządzeń graczy. Serwer sprawdza, czy są możliwe."
        "Ergebnisse kommen von den Geräten der Spieler. Der Server prüft, ob sie möglich sind."
        "Les résultats viennent des appareils des joueurs. Le serveur vérifie qu'ils sont \
         possibles."
        "Los resultados vienen de los dispositivos de los jugadores. El servidor comprueba si \
         son posibles."
        "I risultati arrivano dai dispositivi dei giocatori. Il server controlla se sono \
         possibili."
        "Os resultados vêm dos dispositivos dos jogadores. O servidor verifica se são possíveis."
        "Resultaten komen van de apparaten van de spelers. De server controleert of ze mogelijk \
         zijn."
        "Sonuçlar oyuncuların cihazlarından gelir. Sunucu mümkün olup olmadıklarını denetler.";
    Rules:
        "Rules" "القواعد" "Правила" "Правила" "Zasady" "Regeln" "Règles" "Normas" "Regole"
        "Regras" "Regels" "Kurallar";
    Running:
        "Running" "جارية" "Идут" "Тривають" "Trwające" "Laufend" "En cours" "En curso"
        "In corso" "A decorrer" "Bezig" "Süren";
    Save:
        "Save" "حفظ" "Сохранить" "Зберегти" "Zapisz" "Sichern" "Enregistrer" "Guardar" "Salva"
        "Guardar" "Bewaar" "Kaydet";
    SaveData:
        "Save My Data" "حفظ بياناتي" "Сохранить мои данные" "Зберегти мої дані"
        "Zapisz moje dane" "Meine Daten sichern" "Enregistrer mes données" "Guardar mis datos"
        "Salva i miei dati" "Guardar os meus dados" "Bewaar mijn gegevens" "Verilerimi Kaydet";
    SavedTo:
        "Everything that the server knows about you is in this file now:\n{}"
        "كل ما يعرفه الخادم عنك موجود الآن في هذا الملف:\n{}"
        "Всё, что сервер знает о вас, теперь в этом файле:\n{}"
        "Усе, що сервер знає про вас, тепер у цьому файлі:\n{}"
        "Wszystko, co serwer o Tobie wie, jest teraz w tym pliku:\n{}"
        "Alles, was der Server über dich weiß, ist jetzt in dieser Datei:\n{}"
        "Tout ce que le serveur sait de vous est maintenant dans ce fichier :\n{}"
        "Todo lo que el servidor sabe de ti está ahora en este archivo:\n{}"
        "Tutto ciò che il server sa di te è ora in questo file:\n{}"
        "Tudo o que o servidor sabe sobre ti está agora neste ficheiro:\n{}"
        "Alles wat de server over je weet, staat nu in dit bestand:\n{}"
        "Sunucunun senin hakkında bildiği her şey artık bu dosyada:\n{}";
    Search:
        "Search" "بحث" "Поиск" "Пошук" "Szukaj" "Suchen" "Rechercher" "Buscar" "Cerca"
        "Procurar" "Zoek" "Ara";
    Season:
        "Season" "الموسم" "Сезон" "Сезон" "Sezon" "Saison" "Saison" "Temporada" "Stagione"
        "Época" "Seizoen" "Sezon";
    Security:
        "Security" "الأمان" "Безопасность" "Безпека" "Bezpieczeństwo" "Sicherheit" "Sécurité"
        "Seguridad" "Sicurezza" "Segurança" "Beveiliging" "Güvenlik";
    Seen:
        "Seen {}" "آخر ظهور: {}" "Был(а) в сети: {}" "У мережі: {}" "Ostatnio online: {}"
        "Zuletzt online: {}" "Vu : {}" "Visto: {}" "Visto: {}" "Visto: {}" "Gezien: {}"
        "Son görülme: {}";
    SeenByServer:
        "seen by the server" "شهده الخادم" "подтверждено сервером" "підтверджено сервером"
        "widziane przez serwer" "vom Server gesehen" "vu par le serveur"
        "visto por el servidor" "visto dal server" "visto pelo servidor"
        "door de server gezien" "sunucu gördü";
    Send:
        "Send" "إرسال" "Отправить" "Надіслати" "Wyślij" "Senden" "Envoyer" "Enviar" "Invia"
        "Enviar" "Stuur" "Gönder";
    SentLater:
        "made offline" "دون اتصال" "получено без сети" "отримано без мережі" "zdobyte offline"
        "offline erreicht" "obtenu hors ligne" "logrado sin conexión" "ottenuto offline"
        "obtido offline" "offline behaald" "çevrimdışı kazanıldı";
    ServerNote:
        "Only change this if you run your own server. Empty means the usual one."
        "غيّره فقط إن كنت تشغّل خادمك الخاص. اتركه فارغًا للخادم المعتاد."
        "Меняйте, только если у вас свой сервер. Пустое поле — обычный сервер."
        "Змінюйте, лише якщо маєте власний сервер. Порожнє поле — звичайний сервер."
        "Zmieniaj tylko, jeśli masz własny serwer. Puste pole oznacza zwykły."
        "Ändere das nur, wenn du einen eigenen Server betreibst. Leer bedeutet den üblichen."
        "Ne le changez que si vous avez votre propre serveur. Vide : le serveur habituel."
        "Cámbialo solo si tienes tu propio servidor. Vacío significa el habitual."
        "Modificalo solo se hai un tuo server. Vuoto significa quello solito."
        "Altera só se tiveres o teu próprio servidor. Vazio significa o habitual."
        "Wijzig dit alleen als je een eigen server hebt. Leeg betekent de gewone."
        "Yalnızca kendi sunucun varsa değiştir. Boş bırakılırsa olağan sunucu kullanılır.";
    ServerStatus:
        "Server Status" "حالة الخادم" "Состояние сервера" "Стан сервера" "Stan serwera"
        "Serverstatus" "État du serveur" "Estado del servidor" "Stato del server"
        "Estado do servidor" "Serverstatus" "Sunucu Durumu";
    SetPassword:
        "Set a Password" "تعيين كلمة مرور" "Задать пароль" "Задати пароль" "Ustaw hasło"
        "Passwort festlegen" "Définir un mot de passe" "Crear contraseña" "Imposta password"
        "Definir palavra-passe" "Stel wachtwoord in" "Parola Belirle";
    ShowMore:
        "Show More" "عرض المزيد" "Показать ещё" "Показати ще" "Pokaż więcej" "Mehr anzeigen"
        "Afficher plus" "Mostrar más" "Mostra altro" "Mostrar mais" "Toon meer"
        "Daha Fazla Göster";
    SignInFirst:
        "Sign in to see players, posts and leaderboards. Your achievements work without it, too."
        "سجّل الدخول لرؤية اللاعبين والمنشورات ولوحات الصدارة. تعمل إنجازاتك من دون ذلك أيضًا."
        "Войдите, чтобы видеть игроков, посты и таблицы лидеров. Достижения работают и без \
         входа."
        "Увійдіть, щоб бачити гравців, дописи й таблиці лідерів. Досягнення працюють і без \
         входу."
        "Zaloguj się, aby widzieć graczy, posty i rankingi. Osiągnięcia działają też bez tego."
        "Melde dich an, um Spieler, Beiträge und Bestenlisten zu sehen. Deine Erfolge \
         funktionieren auch ohne Anmeldung."
        "Connectez-vous pour voir les joueurs, les publications et les classements. Vos succès \
         fonctionnent aussi sans cela."
        "Inicia sesión para ver jugadores, publicaciones y clasificaciones. Tus logros \
         funcionan también sin ello."
        "Accedi per vedere giocatori, post e classifiche. I tuoi obiettivi funzionano anche \
         senza."
        "Inicia sessão para ver jogadores, publicações e classificações. As tuas conquistas \
         também funcionam sem isso."
        "Log in om spelers, berichten en ranglijsten te zien. Je prestaties werken ook zonder."
        "Oyuncuları, gönderileri ve sıralamaları görmek için giriş yap. Başarıların girişsiz de \
         çalışır.";
    SignOutOthers:
        "Sign Out All Others" "تسجيل خروج الأجهزة الأخرى" "Выйти на всех других"
        "Вийти на всіх інших" "Wyloguj wszystkie inne" "Alle anderen abmelden"
        "Déconnecter tous les autres" "Cerrar sesión en los demás"
        "Disconnetti tutti gli altri" "Terminar sessão nos outros" "Log alle andere uit"
        "Diğerlerinden Çıkış Yap";
    Since:
        "Since {}" "منذ {}" "С {}" "З {}" "Od {}" "Seit {}" "Depuis le {}" "Desde {}" "Dal {}"
        "Desde {}" "Sinds {}" "Başlangıç: {}";
    Spam:
        "Spam" "رسائل مزعجة" "Спам" "Спам" "Spam" "Spam" "Spam" "Spam" "Spam" "Spam" "Spam"
        "Spam";
    State:
        "State" "الحالة" "Состояние" "Стан" "Stan" "Zustand" "État" "Estado" "Stato" "Estado"
        "Status" "Durum";
    Statistics:
        "Statistics" "الإحصاءات" "Статистика" "Статистика" "Statystyki" "Statistik"
        "Statistiques" "Estadísticas" "Statistiche" "Estatísticas" "Statistieken"
        "İstatistikler";
    Suspended:
        "Account Suspended" "الحساب موقوف" "Аккаунт приостановлен"
        "Обліковий запис призупинено" "Konto zawieszone" "Konto vorübergehend gesperrt"
        "Compte suspendu" "Cuenta suspendida" "Account sospeso" "Conta suspensa"
        "Account geschorst" "Hesap Askıda";
    TakePart:
        "Take Part" "المشاركة" "Участвовать" "Взяти участь" "Weź udział" "Mitmachen"
        "Participer" "Participar" "Partecipa" "Participar" "Doe mee" "Katıl";
    Team:
        "Team of HyperHLE" "فريق HyperHLE" "Команда HyperHLE" "Команда HyperHLE"
        "Zespół HyperHLE" "Team von HyperHLE" "Équipe HyperHLE" "Equipo de HyperHLE"
        "Team di HyperHLE" "Equipa do HyperHLE" "Team van HyperHLE" "HyperHLE Ekibi";
    TextRemoved:
        "The text of your profile was removed" "أُزيل نص ملفك الشخصي"
        "Текст вашего профиля удалён" "Текст вашого профілю видалено"
        "Usunięto tekst Twojego profilu" "Der Text deines Profils wurde entfernt"
        "Le texte de votre profil a été retiré" "Se eliminó el texto de tu perfil"
        "Il testo del tuo profilo è stato rimosso" "O texto do teu perfil foi removido"
        "De tekst van je profiel is verwijderd" "Profil metnin kaldırıldı";
    ThankYou:
        "Thank You" "شكرًا لك" "Спасибо" "Дякуємо" "Dziękujemy" "Danke" "Merci" "Gracias"
        "Grazie" "Obrigado" "Bedankt" "Teşekkürler";
    ThirtyDays:
        "30 Days" "30 يومًا" "30 дней" "30 днів" "30 dni" "30 Tage" "30 jours" "30 días"
        "30 giorni" "30 dias" "30 dagen" "30 Gün";
    ThisDevice:
        "This Device" "هذا الجهاز" "Это устройство" "Цей пристрій" "To urządzenie"
        "Dieses Gerät" "Cet appareil" "Este dispositivo" "Questo dispositivo"
        "Este dispositivo" "Dit apparaat" "Bu Cihaz";
    Title:
        "Title" "العنوان" "Заголовок" "Заголовок" "Tytuł" "Titel" "Titre" "Título" "Titolo"
        "Título" "Titel" "Başlık";
    TooShort:
        "The password needs at least 10 characters."
        "يجب أن تتكون كلمة المرور من 10 أحرف على الأقل."
        "В пароле должно быть не меньше 10 символов."
        "Пароль має містити щонайменше 10 символів." "Hasło musi mieć co najmniej 10 znaków."
        "Das Passwort braucht mindestens 10 Zeichen."
        "Le mot de passe doit avoir au moins 10 caractères."
        "La contraseña necesita al menos 10 caracteres."
        "La password deve avere almeno 10 caratteri."
        "A palavra-passe precisa de pelo menos 10 caracteres."
        "Het wachtwoord moet minstens 10 tekens hebben." "Parola en az 10 karakter olmalı.";
    Top: "Top" "الأعلى" "Топ" "Топ" "Top" "Top" "Top" "Top" "Top" "Top" "Top" "Zirve";
    TryAgain:
        "Try Again" "إعادة المحاولة" "Повторить" "Повторити" "Spróbuj ponownie"
        "Noch einmal versuchen" "Réessayer" "Reintentar" "Riprova" "Tentar novamente"
        "Probeer opnieuw" "Tekrar Dene";
    TurnOff:
        "Turn Off" "إيقاف" "Выключить" "Вимкнути" "Wyłącz" "Ausschalten" "Désactiver"
        "Desactivar" "Disattiva" "Desativar" "Zet uit" "Kapat";
    TurnOn:
        "Turn On" "تفعيل" "Включить" "Увімкнути" "Włącz" "Einschalten" "Activer" "Activar"
        "Attiva" "Ativar" "Zet aan" "Aç";
    TwoFactors:
        "Two-Factor Authentication" "المصادقة الثنائية" "Двухфакторная защита"
        "Двофакторний захист" "Weryfikacja dwuetapowa" "Zwei-Faktor-Authentifizierung"
        "Authentification à deux facteurs" "Verificación en dos pasos"
        "Autenticazione a due fattori" "Autenticação de dois fatores" "Tweestapsverificatie"
        "İki Aşamalı Doğrulama";
    TwoFactorsNote:
        "Then a code from an app on your phone is needed to sign in with the password."
        "عندها يلزم رمز من تطبيق على هاتفك لتسجيل الدخول بكلمة المرور."
        "Тогда для входа по паролю понадобится код из приложения на телефоне."
        "Тоді для входу за паролем знадобиться код із застосунку на телефоні."
        "Wtedy do logowania hasłem potrzebny jest kod z aplikacji w telefonie."
        "Dann braucht die Anmeldung mit Passwort auch einen Code aus einer App auf deinem \
         Telefon."
        "Un code d'une application de votre téléphone sera alors demandé avec le mot de passe."
        "Entonces hará falta un código de una app del teléfono para entrar con la contraseña."
        "Per accedere con la password servirà anche un codice da un'app sul telefono."
        "Assim é preciso um código de uma app no telemóvel para entrar com a palavra-passe."
        "Dan is er een code uit een app op je telefoon nodig om met het wachtwoord in te loggen."
        "O zaman parolayla giriş için telefonundaki bir uygulamadan kod gerekir.";
    Unblock:
        "Unblock" "إلغاء الحظر" "Разблокировать" "Розблокувати" "Odblokuj" "Freigeben"
        "Débloquer" "Desbloquear" "Sblocca" "Desbloquear" "Deblokkeer" "Engeli Kaldır";
    Unfollow:
        "Stop Following" "إلغاء المتابعة" "Отписаться" "Відписатися" "Przestań obserwować"
        "Nicht mehr folgen" "Ne plus suivre" "Dejar de seguir" "Non seguire più"
        "Deixar de seguir" "Niet meer volgen" "Takibi Bırak";
    Unreachable:
        "The server can't be reached. Your achievements are kept on this device."
        "تعذّر الوصول إلى الخادم. تُحفظ إنجازاتك على هذا الجهاز."
        "Сервер недоступен. Ваши достижения сохраняются на этом устройстве."
        "Сервер недоступний. Ваші досягнення зберігаються на цьому пристрої."
        "Nie można połączyć się z serwerem. Twoje osiągnięcia są zapisywane na tym urządzeniu."
        "Der Server ist nicht erreichbar. Deine Erfolge bleiben auf diesem Gerät gespeichert."
        "Le serveur est injoignable. Vos succès sont conservés sur cet appareil."
        "No se puede contactar con el servidor. Tus logros se guardan en este dispositivo."
        "Il server non è raggiungibile. I tuoi obiettivi restano salvati su questo dispositivo."
        "Não é possível contactar o servidor. As tuas conquistas ficam guardadas neste \
         dispositivo."
        "De server is niet bereikbaar. Je prestaties worden op dit apparaat bewaard."
        "Sunucuya ulaşılamıyor. Başarıların bu cihazda saklanır.";
    Until:
        "Until {}" "حتى {}" "До {}" "До {}" "Do {}" "Bis {}" "Jusqu'au {}" "Hasta {}"
        "Fino al {}" "Até {}" "Tot {}" "Bitiş: {}";
    Warning:
        "Warning" "تحذير" "Предупреждение" "Попередження" "Ostrzeżenie" "Verwarnung"
        "Avertissement" "Advertencia" "Avviso" "Aviso" "Waarschuwing" "Uyarı";
    Welcome:
        "Welcome back!" "مرحبًا بعودتك!" "С возвращением!" "З поверненням!" "Witaj ponownie!"
        "Willkommen zurück!" "Bon retour !" "¡Hola de nuevo!" "Bentornato!" "Olá de novo!"
        "Welkom terug!" "Tekrar hoş geldin!";
    WhoIsFirst:
        "Who is first" "من يسبق الجميع" "Кто первый" "Хто перший" "Kto pierwszy"
        "Wer es zuerst schafft" "Le premier arrivé" "Quién llega primero" "Chi arriva primo"
        "Quem chega primeiro" "Wie is het eerst" "İlk kim yapacak";
    WithCheat:
        "with a cheat" "باستخدام غش" "с читом" "з читом" "z oszustwem" "mit Schummelhilfe"
        "avec une triche" "con trampas" "con un trucco" "com batota" "met een cheat" "hileyle";
    WithPassword:
        "Sign In with a Password" "الدخول بكلمة مرور" "Войти с паролем" "Увійти з паролем"
        "Zaloguj hasłem" "Mit Passwort anmelden" "Se connecter avec un mot de passe"
        "Entrar con contraseña" "Accedi con password" "Entrar com palavra-passe"
        "Inloggen met wachtwoord" "Parolayla Giriş Yap";
    Works:
        "Everything works" "كل شيء يعمل" "Всё работает" "Усе працює" "Wszystko działa"
        "Alles funktioniert" "Tout fonctionne" "Todo funciona" "Funziona tutto" "Tudo funciona"
        "Alles werkt" "Her şey çalışıyor";
    Write:
        "Write" "كتابة" "Написать" "Написати" "Napisz" "Schreiben" "Écrire" "Escribir" "Scrivi"
        "Escrever" "Schrijf" "Yaz";
    WritePost:
        "Write a Post" "كتابة منشور" "Написать пост" "Написати допис" "Napisz post"
        "Beitrag schreiben" "Écrire une publication" "Escribir una publicación"
        "Scrivi un post" "Escrever uma publicação" "Schrijf een bericht" "Gönderi Yaz";
    WrongCode:
        "This code isn't right." "هذا الرمز غير صحيح." "Неверный код." "Неправильний код."
        "Ten kod jest nieprawidłowy." "Dieser Code stimmt nicht." "Ce code n'est pas correct."
        "Este código no es correcto." "Questo codice non è corretto."
        "Este código não está certo." "Deze code klopt niet." "Bu kod doğru değil.";
    WrongPassword:
        "The name or the password isn't right." "الاسم أو كلمة المرور غير صحيحة."
        "Неверное имя или пароль." "Неправильне ім'я або пароль."
        "Nazwa lub hasło są nieprawidłowe." "Name oder Passwort stimmt nicht."
        "Le nom ou le mot de passe est incorrect."
        "El nombre o la contraseña no son correctos." "Il nome o la password non è corretto."
        "O nome ou a palavra-passe não está certo." "De naam of het wachtwoord klopt niet."
        "Ad veya parola doğru değil.";
    YouAre:
        "You are #{}" "ترتيبك: {}" "Ваше место: {}" "Ваше місце: {}" "Twoje miejsce: {}"
        "Du bist auf Platz {}" "Vous êtes n° {}" "Eres el n.º {}" "Sei al n. {}"
        "Estás em {}.º" "Je staat op {}" "Sıran: {}";
    YouAreOf:
        "You are #{} of {}" "ترتيبك: {} من {}" "Ваше место: {} из {}" "Ваше місце: {} з {}"
        "Twoje miejsce: {} z {}" "Du bist auf Platz {} von {}" "Vous êtes n° {} sur {}"
        "Eres el n.º {} de {}" "Sei al n. {} di {}" "Estás em {}.º de {}"
        "Je staat op {} van {}" "Sıran: {} / {}";
    YouFollow:
        "You Follow" "تتابعهم" "Ваши подписки" "Ваші підписки" "Obserwujesz" "Du folgst"
        "Vous suivez" "Sigues a" "Segui" "Segues" "Jij volgt" "Takip Ettiklerin";
    YourReport:
        "Your report" "بلاغك" "Ваша жалоба" "Ваша скарга" "Twoje zgłoszenie" "Deine Meldung"
        "Votre signalement" "Tu denuncia" "La tua segnalazione" "A tua denúncia" "Je melding"
        "Şikâyetin";
    YourRole:
        "Your role" "دورك" "Ваша роль" "Ваша роль" "Twoja rola" "Deine Rolle" "Votre rôle"
        "Tu función" "Il tuo ruolo" "A tua função" "Je rol" "Rolün";
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A place without a value, or the other way around, would only be seen by
    /// those who use that language.
    #[test]
    fn languages_agree() {
        for key in ALL {
            let texts = all_of(*key);
            let places = |text: &str| text.matches("{}").count();
            for text in texts {
                assert!(!text.trim().is_empty(), "{key:?}");
                assert_eq!(places(text), places(texts[0]), "{key:?}: {text}");
            }
        }
        assert_eq!(
            format(Language::German, T::YouAreOf, &["2", "3"]),
            "Du bist auf Platz 2 von 3"
        );
    }
}
