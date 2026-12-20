---
name: turan-design
description: Turan'ın Rust/GPUI ekranlarını ve eklenti arayüzlerini mevcut minimal glass tasarım diliyle oluştururken, düzenlerken veya görsel olarak incelerken kullan.
---

# Turan tasarım dili

Turan, klavyeyle hızlı kullanılan bir masaüstü launcher'ıdır. Yeni ekranlar ana launcher'ın devamı gibi görünmeli: kompakt, sakin, cam yüzeyli ve içerik odaklı. Eklenti ekranları da aynı dili kullanır.

## Kod kaynakları

Yollar proje köküne göredir. Değişiklikten önce ilgili ekranı ve gereken kaynakları oku; ölçüler ve API'ler için güncel kodu esas al:

- `src/appearance.rs`: `Palette`, açık/koyu tema, `surface()` ve `divider()`.
- `src/glass.rs`: yerel pencere cam altyapısı.
- `src/launcher.rs`: ana arama alanı, liste satırları, seçim ve boşluklar.
- `src/ui/select.rs`: ortak `GlassSelect` ve `SelectOption`.
- `src/command_icons.rs`: SVG sembolleri ve uygulama asset yolları.
- `src/plugin_screen.rs`, `src/plugin_form.rs`: host tarafından çizilen eklenti ekranları ve kontrolleri.

## Yüzeyler ve renkler

- Renkleri `Palette::current(cx)` üzerinden al; ekranlara özel sabit gri/beyaz/siyah renkler ekleme.
- Normal yüzeylerde `palette.surface(palette.card/inset/selected/...)`, ayırıcılarda `palette.divider()` kullan. Metin ve durum renkleri için ilgili palette alanını seç.
- Cam etkisini pencere ve ortak tema üretir. Büyük opak paneller, iç içe kartlar ve her bölümü çerçeveleyen tasarımlar yerine az sayıda hafif yüzey kullan.
- Açılır menüler okunabilirlik istisnasıdır: arkadaki yazıyı seçeneklere karıştırmayacak kadar örtücü olmalı. İnce kenarlık, yuvarlatılmış köşeler ve küçük iç boşluklarla glass dilini koru. Menüye körlemesine düşük opacity uygulama.
- Hover ve seçili durumlar anlaşılır biçimde ayrılsın. Açık ve koyu temada kontrastı kontrol et.

## Ölçek ve yerleşim

Bunlar başlangıç referanslarıdır; komşu bileşenin ölçülerini tercih et:

| Öğe | Referans |
| --- | --- |
| Gövde ve yanıt metni | 13 px, 19 px satır yüksekliği |
| İkincil metin ve kontrol etiketi | 11–12 px |
| Kompakt başlık ve sohbet girdisi | 14 px; girdide yaklaşık 22 px satır yüksekliği |
| Ana arama metni | 22 px, yaklaşık 30 px satır yüksekliği |
| Küçük ikon eylemi | 24 × 24 px |
| Kompakt select | yaklaşık 30 px yükseklik |
| Ana liste satırı | yaklaşık 52 px yükseklik |
| Yatay ekran boşluğu | mevcut ekrana göre yaklaşık 18–24 px |
| İlişkili kontroller arası boşluk | yaklaşık 8 px |

- Büyük form başlıkları, yüksek butonlar ve geniş dolu cevap kartları yerine kompakt kontroller kullan.
- Büyük yazıya küçük gövde satır yüksekliğini miras bırakma. Input yüksekliği, satır yüksekliği ve iç boşluğu birlikte değerlendir. `günaydın`, `gypq`, `İĞŞç` örneklerinde harflerin altı ve üstü kesilmemeli.
- Kontrolleri pencere kenarına yapıştırma. Başlık, içerik ve girdi alanının hizasını bilinçli kur.
- Dar alanda `min_w_0`, uygun flex davranışı ve gerektiğinde truncate kullan. Tam yanıt metnini sığdırmak için kesme; kaydırılabilir içerikte göster.

## Ortak bileşenler

- Yeniden kullanılabilir görsel kontroller ana Rust projesinde `src/ui/` altında yaşar. Eklentiler bunları veriyle tanımlar; her eklentiye ayrı select veya tema yazma.
- Select için `GlassSelect` kullan. Tetikleyicide iç boşluk, solda değer, sağda chevron; menüde belirgin hover/seçim, klavye gezinmesi ve gerektiğinde arama olmalı.
- SVG'lerde uygulamanın asset yollarını kullan: `Icon::empty().path(Symbol::ChevronDown.path())`. Asset yükleyicisinde bulunmayan varsayılan ikonlara veya emoji ikamelere güvenme.
- İkincil eylemleri ilgili içeriğin yanına küçük ikon ve tooltip ile yerleştir. Her eylem için ayrı alt buton satırı ekleme. İkon eyleminin işlevini tooltip veya erişilebilir etiketle belirt.
- Loading, hata ve boş durumlarını aynı ölçekte göster. Odak, seçili satır ve disabled durumları görünür kalsın.

## Mevcut ekran kararları

Bunlar mevcut ürün kararlarıdır; kullanıcı farklı bir akış istediğinde talebine göre güncelle:

- Çeviride metin üstteki ana arama alanına girilir; sonuç gelince arama alanı kaybolmaz. Dil seçimleri altındaki kompakt araç satırında sağa hizalanır.
- DeepSeek Chat açılışında önce **New Chat**, altında kayıtlı konuşmalar listelenir. Seçim sohbeti açar; geri dönüş listeye gider ve liste yenilenir.
- Sohbet girdisi launcher gibi kompakt ve tek satırlıdır. **Enter gönderir**; görünmeyen alt satır oluşturmaz. Boş gönderimi ve bekleyen isteğin yinelenmesini engelle.
- Sohbet içindeki New Chat eylemi girdinin sağında küçük artı ikonudur. Yeni sohbet eski konuşmaları silmez.
- Kopyalama ikonu ilgili asistan yanıtının yanında bulunur. Büyük “Copy Last Reply” alt butonu ekleme.
- Asistan yanıtlarını büyük opak kartlara dönüştürme; içerik, boşluk ve gerektiğinde hafif yüzey farkıyla ayır.

## Doğrulama

İlgili ekranı ana launcher ile karşılaştır: ölçek, boşluk, yüzey, ikon ve odak davranışı aynı aileden görünmeli. Açılmış select'in arkadaki metni örtmesini, uzun/diyakritikli metinleri, uzun yanıtları, Enter/Escape davranışını ve geri dönüşü kontrol et. Görsel inceleme yapılamadıysa bunu belirt; derleme veya test başarısını görsel onay olarak sunma.
