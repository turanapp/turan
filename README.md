# Turan

Rust ve GPUI ile yazılmış, klavye odaklı bir macOS uygulama başlatıcısı.

## Çalıştırma

Güncel Rust ve macOS SDK'sı gerekir. Depo dizininde:

```sh
cargo run
```

`cargo run`, macOS’ta `target/macos/Turan.app` paketini oluşturur ve Turan’ı menü çubuğunda başlatır. Arama penceresini **Option + Space** veya menü çubuğundaki **Show** ile aç. Geliştirme sırasında eski bir Turan örneği açıksa menü çubuğundan **Quit** ile kapatıp yeniden çalıştır. Pencere açıldığında arama alanı odaktadır. Sonuçlar 20’şer gösterilir. Alt çubuktaki oklarla sayfa değiştirebilir veya ok tuşlarıyla sayfa sınırını geçebilirsin. Arama, tüm katalogda çalışır. Yazdıkça sonuçlar sıralanır. Tam ad, adın başlangıcı ve adın içindeki eşleşmeler önce gelir. Örneğin `gc` yazarak Google Chrome'u da bulabilirsin.

| Kontrol | İşlev |
| --- | --- |
| ↑ / ↓ | Sonuçlar arasında gezin |
| Enter veya tıklama | Seçili uygulamayı aç veya hesap sonucunu kopyala |
| Esc | Pencereyi kapat |
| Option + Space | Pencereyi sistem genelinde aç veya kapat |
| Command + Q | Turan’dan tamamen çık |

Uygulama listesi başlangıçta macOS'un sistem, genel ve kullanıcı Applications dizinlerinden okunur. Turan pencere kapandıktan sonra arka planda çalışır. Kısayol başka bir uygulama tarafından kullanılıyorsa Turan terminale bir hata yazar.

## macOS release paketi

Dağıtım için Xcode komut satırı araçları, Anahtar Zinciri’nde özel anahtarıyla birlikte bir **Developer ID Application** sertifikası ve Apple notarization kimlik bilgileri gerekir. Notarization profilini bir kez oluştur. İstendiğinde Apple ID için uygulamaya özel parolanı gir.

```sh
xcrun notarytool store-credentials turan-notary \
  --apple-id "apple-id@example.com" --team-id "TEAMID"
```

Sonra daha önce yayınlanandan büyük bir build numarasıyla release üret:

```sh
export TURAN_DEVELOPER_ID='Developer ID Application: Ad Soyad (TEAMID)'
export TURAN_NOTARY_PROFILE='turan-notary'
./macos/release.sh --build-number 42
```

Betik görünür sürümü `Cargo.toml` dosyasından, derleme numarasını `--build-number` seçeneğinden alır. Turan.app’i Hardened Runtime ile imzalar, DMG’yi imzalar ve Apple’a gönderir. Notarization kabul edilip bilet DMG’ye eklenerek doğrulandıktan sonra dosya `target/macos/releases/` altında görünür. Betik mevcut bir release dosyasının üzerine yazmaz.

Varsayılan hedef Rust kurulumunun ana mimarisidir. Intel paketi için `TURAN_RELEASE_TARGET=x86_64-apple-darwin`, Apple Silicon için `TURAN_RELEASE_TARGET=aarch64-apple-darwin` kullan. Seçilen Rust hedefinin kurulu olması gerekir. Her çalıştırma tek mimari için bir DMG üretir. [Apple dağıtım kılavuzu](https://developer.apple.com/documentation/xcode/packaging-mac-software-for-distribution)

### Sparkle güncellemeleri

Release betiği, aşağıdaki iki değer birlikte verilirse imzalı pakete Sparkle ekler. Bu değerler tanımlanana kadar release betiği standart DMG üretir. `cargo run` geliştirme paketinde Sparkle yüklenmez.

```sh
export TURAN_SPARKLE_FEED_URL='https://example.com/turan/appcast.xml'
export TURAN_SPARKLE_PUBLIC_KEY='<generate_keys çıktısındaki herkese açık EdDSA anahtarı>'
./macos/release.sh --build-number 43
```

Betik Sparkle 2.10.1 arşivini resmi GitHub sürümünden alır ve sabit SHA-256 değeriyle doğrular. İndirilmiş aynı arşivi kullanmak için `TURAN_SPARKLE_ARCHIVE` değişkenine dosya yolunu ver. Güncelleme imzalama özel anahtarı yayın iş akışında saklanır. Uygulama paketine yalnızca herkese açık doğrulama anahtarı yazılır. [Sparkle kurulum ve imzalama belgeleri](https://sparkle-project.org/documentation/)

Yapılandırılmış release paketinde menü çubuğundan **Check for Updates…** kullanılabilir. Otomatik kontrol varsayılan olarak kapalıdır. Dağıtım deposu açıldığında notarize edilmiş DMG’yi Sparkle ile imzalayıp GitHub Releases’e yükleyeceğiz ve appcast’i sabit HTTPS adresinde yayınlayacağız.

## Girişte başlatma

**Settings → General → Launch at Login** seçeneğiyle Turan’ı macOS oturumu açıldığında menü çubuğunda başlatabilirsin. Arama penceresi kısayolla veya **Show** ile açılır. Bu ayar macOS 13 ve sonrasında geçerlidir. macOS onay isterse **Open Login Items** bağlantısından Turan’a izin ver.

## Hesap makinesi

Arama alanına `2+2` veya `(8+4)/3` yaz. Sonuç anında görünür. `Enter` ile sonucu panoya kopyalayabilirsin.

## Pano geçmişi

Ana listede **Clipboard History** öğesini seçip `Enter` tuşuna bas veya öğeye tıkla. İçeride arama alanına yazarak geçmişi filtrele. `Enter` seçili metni satır sonlarıyla birlikte tekrar panoya koyar. `Esc` ana listeye döner.

Turan çalışırken panoya gelen son 100 farklı metin veya görseli yerel SQLite dosyasında saklar. PNG, TIFF ve JPEG görselleri listede küçük önizlemelerle görünür. Bir kaydı ok tuşlarıyla veya tıklayarak seçtiğinde sağda büyük görsel önizlemesi veya satır sonlarıyla birlikte tam metin görünür. `Enter` görseli kendi biçiminde yeniden panoya kopyalar. Geçmişin toplam içerik sınırı 48 MiB’dir. 16 KiB üzerindeki metinler, 12 MiB veya 24 megapiksel üzerindeki görseller ve macOS panosunda gizli, geçici, otomatik üretilmiş veya başka cihazdan gelmiş olarak işaretlenen içerikler atlanır. Gizli olarak işaretlenmemiş metinler geçmişe girebilir.

## Menü çubuğu ve döviz

macOS menü çubuğundaki **Turan** simgesinden **Show**, **Settings** ve **Quit** seçeneklerine ulaşabilirsin. Settings penceresindeki aramalı listeden varsayılan para birimini koduyla veya adıyla seç ve Save’e bas. İlk değer macOS bölge ayarından alınır ve değişiklikler yerel SQLite dosyasına kaydedilir.

`3 usd` varsayılan para birimine, `3 usd to eur` ise açıkça belirtilen hedefe çevirir. Sonucun altında kullanılan birim kur ve kur tarihi görünür. `Enter` tutarı ve para birimi kodunu panoya kopyalar. Turan Frankfurter’ın EUR bazlı kur tablosunu yerel SQLite’ta bir saat saklar ve süre dolduğunda yeniler. Bu sırada eski kurlar dönüşümde kullanılmaz. Tutarlar ve arama metinleri ağ isteğine eklenmez.

**Use Current Location** seçeneği varsayılan para birimini bulunduğun ülkeye göre önerir. Konum izni için Turan’ı `cargo run` ile uygulama paketi olarak aç. macOS yalnızca bu düğmeye bastığında izin ister. Ülke Apple’ın ters coğrafi kodlamasıyla yaklaşık konumdan belirlenir. Turan koordinatları saklamaz ve öneriyi ancak **Save** ile onayladığında ayar olarak kaydeder.

## Hava durumu

Ana listede `weather` yazarak **Weather** komutunu aç. Şehir adını yaz, bölge ve ülke bilgileriyle listelenen sonuçlardan birini seç ve `Enter` tuşuna bas. `weather İstanbul` veya `weather Paris, France` ile doğrudan şehir araması da yapabilirsin. Bulunduğun yerin tahmini için **Use Current Location** düğmesini seç. Düğmenin yanında yaklaşık konumun Open-Meteo’ya gönderileceği belirtilir.

Hava durumu sonucunu seçtiğinde sağda bugünün ve sonraki üç günün tahmini, hava durumu simgesi ve en düşük/en yüksek sıcaklıklar görünür. Veriler Open-Meteo’dan gelir. Şehir ararken arama metni ve macOS dil kodu, tahmin alırken seçilen şehrin koordinatları veya açıkça konumunu kullanmayı seçtiğinde yaklaşık cihaz koordinatları servise gönderilir. Sonuçlar 10 dakika bellekte tutulur. Turan ham konum verisini diske yazmaz.

## Force Quit

Ana aramadan **Force Quit** komutunu aç. Çalışan uygulamaları yazarak filtrele, birini seç ve `Enter` ile onay panelini aç. İkinci kez `Enter` tuşuna bastığında seçili uygulama zorla kapanır. `Esc` onayı iptal eder.

## Calendar

Ana aramada **Calendar** aylık takvim tablosunu açar. Ok tuşlarıyla günler arasında gezin, üstteki oklarla ay değiştir ve **Today** ile bugüne dön. Etkinlik olan günler küçük bir noktayla işaretlenir. Bir günü seçtiğinde sağ panelde etkinlikler saatleriyle listelenir. Etkinlikleri görmek için macOS Takvim erişimi gerekir. İlk açılışta erişimi sağ panelden isteyebilirsin.

**Calendar Events**, bugünden itibaren yedi günlük etkinlikleri tarih ve saate göre listeler. Başlığa, tarihe veya takvim adına göre filtrelemek için arama alanına yaz. Bir etkinliği seçtiğinde başlangıcı, bitişi, konumu, açıklaması ve varsa toplantı bağlantısı sağda görünür. `Esc` ana listeye döner.

İlk açılışta macOS takvim okuma izni ister. Bunun için `cargo run` ile Turan.app’i başlat. Etkinlikler cihazdaki Takvim’den okunur ve Turan tarafından diske kaydedilmez.

## Kısayollar

**Settings → Shortcuts** altında **Show Turan** veya bir pencere yönetimi komutu seç. `Option+Space` ya da `Control+Option+Left` biçiminde kısayolu yazıp **Save** ile kaydet. **Reset**, Turan’ın kısayolunu `Option+Space` olarak geri yükler. **Remove**, pencere komutunun atamasını kaldırır. Kullanımdaki kısayollar değişiklik uygulanmadan önce kontrol edilir. Atamalar yerel SQLite dosyasına kaydedilir.

## Pencere yönetimi

Turan’ın kendi penceresini bulunduğu ekranda ortalamak için **Center Turan** komutunu seç. Aramada `ortala` da yazabilirsin.

Yerleştirmek istediğin pencere odaktayken Turan’ı kendi kısayoluyla aç (varsayılan `Option + Space`). `window` yazarak komutları listele veya `Left Half`, `Maximize Height`, `Center Window` ya da `Move to Next Display` gibi bir komut ara. `Enter` ile uygula. Birden fazla ekran bağlıysa ekran adıyla da arayabilirsin.

İlk komutta macOS, Turan için Erişilebilirlik izni isteyebilir. Sistem Ayarları → Gizlilik ve Güvenlik → Erişilebilirlik bölümünden izin verdikten sonra komutu yeniden çalıştır. Yerleşimler menü çubuğu ve Dock dışındaki kullanılabilir ekran alanını kullanır.

## Quick Links ve Snippets

**Settings → Quick Links** üzerinden HTTP veya HTTPS bağlantıları kaydet. Ana aramada adını ya da anahtar kelimesini yazıp Enter ile aç. Arama şablonu için URL’ye `{query}` ekle. Örneğin `https://example.com/search?q={query}` adresine `docs` anahtar kelimesini verirsen `docs release notes` arama metnini URL’ye ekler. Anahtar kelimeden sonra boşluk bırakınca kelime arama alanında rozet olur. Yazdığın metinle hedef adres sonuç satırında güncellenir. Rozete tıklayarak veya Esc ile ana aramaya dönebilirsin. `quick links` kayıtlı bağlantıları listeler.

**Settings → Snippets** üzerinden sık kullandığın metinleri kaydet. `snippet adres` ile başlığa veya anahtar kelimeye göre ara. Tam metin sağda görünür, Enter metni satır sonlarıyla birlikte kopyalar. Quick Links ve Snippets kayıtları yerel SQLite’ta tutulur.

## Quick Notes

Ana aramadan **Quick Notes** öğesini aç. **New Note** ile çok satırlı bir not yaz, **Save** veya `⌘S` ile kaydet. İlk dolu satır başlık olarak görünür. Notları başlık ve içerikte arayabilir, sağ panelde önizleyebilir ve Enter ile düzenleyebilirsin. Bir notu kaldırmak için düzenleyicideki **Delete Note** düğmesine bas ve onayla.

`note alışveriş listesi` gibi bir sorgu için **Save Quick Note** sonucu görünür. Enter ile metni doğrudan yerel SQLite’a kaydedersin.

## Commands

**Settings → Commands** sekmesinde komutları yerel SQLite’a kaydet. İstersen bir anahtar kelime ekle. Ana aramada kayıt adını seçince veya anahtar kelimeden sonra boşluk ya da iki nokta girince rozet açılır. Rozetin yanına parametreyi yaz, aşağıda çalışacak komutu gör ve Enter ile çalıştır. Parametreyi boş bırakırsan onu içeren argüman atlanır. Sabit komutlarda anahtar kelime ve parametre isteğe bağlıdır.

| Anahtar kelime | Kayıtlı komut | Arama örneği |
| --- | --- | --- |
| `code` | `code {path}` | `code ~/Projects/my app` |
| `project` | `open -a Terminal ~/Projects/{project}` | `project:x` |

`{path}` için eşleşen dosya ve klasörler listelenir. Ok tuşlarıyla öneriyi seçip Tab ile yolu doldur. Klasör tamamlandığında alt öğeleri aramaya devam edebilirsin. Enter komutu çalıştırır. Her komut tek bir isteğe bağlı parametre adı kullanır. Parametre metni tek parça olarak argümana aktarılır. Komut satırında sabit boşluklu argümanları tırnak içine alabilirsin. Turan komutu doğrudan başlatır. `code` örneği için VS Code CLI kurulu olmalıdır.

## System Actions

Ana aramada `system actions` ile **Lock Screen**, **Toggle Dark Mode** ve **Empty Trash** komutlarını listele. Çöp boşaltılmadan önce ayrı bir onay penceresi açılır. macOS komuta göre Otomasyon veya Erişilebilirlik izni isteyebilir.

## Zamanlı kapatma

Ana aramada **Schedule Shutdown** öğesini aç. Listeden 15 dakika, 30 dakika, 1 saat, 2 saat veya 3 saat seç. Kendi süreni `45m` veya `1h 30m` olarak girebilirsin. Ana aramada `shutdown 1h` veya `3 saat sonra kapat` da çalışır.

Planlanan saati görmek veya planı iptal etmek için **Cancel Scheduled Shutdown** öğesini bul. Arama penceresini kapatabilirsin. Planın çalışması için Turan menü çubuğunda çalışmaya devam etmeli. Turan’dan çıkmak planı iptal eder. Mac uyuyorsa Turan onu uyandırmaz. İlk kullanımda macOS, Finder’a komut göndermek için Otomasyon izni isteyebilir.

## File Search

**File Search** komutunu açıp dosya ya da klasör adını yaz. Turan yerel Spotlight indeksinden en fazla 100 eşleşme gösterir. Sonucun yolunu listede görebilirsin. Enter ile aç, Command + Enter ile Finder’da göster veya Shift + Command + C ile yolu kopyala. Esc ana aramaya döner.

## Sistem performansı

Ana aramada **System Performance** öğesini aç. Panel toplam CPU kullanımını, yaklaşık fiziksel RAM kullanımını ve başlangıç diskinin doluluk oranını gösterir. Alt bölümde CPU ve RAM kullanımına göre ilk beş uygulama görünür. Bir uygulamanın CPU değeri yüzde 100 ise bir çekirdeği tamamen kullanıyordur. RAM sütununda uygulamanın fiziksel bellek kullanımı ve toplam RAM’e oranı gösterilir. Değerler panel açıkken saniyede bir güncellenir. Esc ana aramaya döner.

## Modül ekleme

[src/search.rs](src/search.rs) içindeki `SearchProvider` arayüzü sorgu metnini alır. Her sonuç bir başlık, kısa açıklama, tür, sıralama puanı ve çalıştırılacak eylem taşır. [Applications](src/applications.rs) bunun ilk uygulaması. Yeni bir sağlayıcıyı [Launcher::new](src/launcher.rs) içindeki sağlayıcı listesine ekleyerek ortak sonuç listesine bağlayabilirsin.

## Yerel kullanım sıralaması

Turan, başarıyla açtığı her uygulama için açılış sayısını, son açılış zamanını ve kullanım puanını `~/Library/Application Support/Turan/turan.sqlite3` dosyasında saklar. Kayıtlar uygulamanın macOS bundle ID’siyle, bu bilgi yoksa uygulamanın tam yoluyla eşleştirilir. Arama metinleri ve Turan dışındaki açılışlar kaydedilmez. Kullanım verileri cihaz dışına gönderilmez.

Her başarılı açılış puana 1 ekler. Önceki açılışların katkısı her 7 günde yarıya iner. Sorgu boşken kullanım puanı, sorgu varken metin eşleşmesi önce gelir. Kullanım verisi olmayan sonuçlar alfabetik sıralanır.
