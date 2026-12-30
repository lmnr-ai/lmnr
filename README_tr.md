[English](README.md) | Türkçe

<a href="https://www.ycombinator.com/companies/laminar-ai">![Statik rozet](https://img.shields.io/badge/Y%20Combinator-S24-orange)</a>
<a href="https://x.com/lmnrai">![X (eski adıyla Twitter) Takip](https://img.shields.io/twitter/follow/lmnrai)</a>
<a href="https://www.linkedin.com/company/lmnr-ai">![LinkedIn](https://img.shields.io/badge/-LinkedIn-blue?style=flat-square&logo=Linkedin&logoColor=white&link=https://www.linkedin.com/company/lmnr-ai)</a>
<a href="https://discord.gg/nNFUUDAKub"> ![Statik rozet](https://img.shields.io/badge/Join_Discord-464646?&logo=discord&logoColor=5865F2) </a>

![Laminar afişi](./images/laminar-banner.png)

# Laminar

[Laminar](https://laminar.sh), yapay zeka ajanları için özel olarak tasarlanmış açık kaynaklı bir gözlemlenebilirlik platformudur.

- [x] Tracing. [Dokümanlar](https://laminar.sh/docs/tracing/introduction)
    - [x] OpenTelemetry-native güçlü tracing SDK'sı - **Vercel AI SDK, Browser Use, Stagehand, LangChain, OpenAI, Anthropic, Gemini ve daha fazlasını** otomatik olarak izlemek için 1 satır kod.
- [x] Signals. [Dokümanlar](https://laminar.sh/docs/signals/introduction)
    - [x] Ajanınızda izlemek istediğiniz herhangi bir davranışı sade bir dille tanımlayın (ör. "ajan bir döngüde takılı kaldı")
    - [x] Laminar her ajan çalıştırmasını okur ve bu gerçekleştiğinde sizi Slack'te bilgilendirir.
- [x] Evals. [Dokümanlar](https://laminar.sh/docs/evaluations/introduction)
    - [x] Eval'leri yerelde veya CI/CD hattında çalıştırmak için belirli bir yaklaşımı dayatmayan, genişletilebilir SDK ve CLI.
    - [x] Eval'leri görselleştirmek ve sonuçları karşılaştırmak için arayüz.
- [x] [MCP](https://laminar.sh/docs/platform/mcp) / [CLI](https://laminar.sh/docs/platform/cli) kodlama ajanınız için erişim
    - [x] Trace, span, metrik ve olayları SQL ile sorgulayın
    - [x] Kodlama ajanınızın sorunları trace'lerinize bakarak incelemesine ve ayıklamasına izin verin
- [x] Dashboards. [Dokümanlar](https://laminar.sh/docs/custom-dashboards/overview)
    - [x] Trace'ler, metrikler ve olaylar için özel SQL sorgularını destekleyen güçlü bir pano oluşturucu.
- [x] Veri etiketleme ve Dataset'ler. [Dokümanlar](https://laminar.sh/docs/datasets/introduction)
    - [x] Hızlı veri etiketleme ve eval'ler için dataset oluşturma amacıyla özel veri görüntüleme arayüzü.
- [x] Son derece yüksek performans.
    - [x] Rust ile yazıldı 🦀
    - [x] Verimli alma ve depolama için 20x trace sıkıştırması. Daha fazlasını [burada](https://laminar.sh/blog/laminar-20x-agent-trace-compression) okuyun.
    - [x] Trace'leri gerçekleştikleri anda görüntülemek için özel gerçek zamanlı motor.
    - [x] Span verisi üzerinde ultra hızlı tam metin arama.
    - [x] Tracing verisi için gRPC dışa aktarıcı.

![Trace'ler](./images/trace-screenshot.png)

## Dokümantasyon

Tüm dokümantasyona buradan bakın: [laminar.sh/docs](https://laminar.sh/docs).

## Başlarken

Başlamanın en hızlı ve en kolay yolu yönetilen platformumuzdur -> [laminar.sh](https://laminar.sh)

### Docker compose ile kendi sunucunuzda barındırma

Laminar'ı yerelde kendi sunucunuzda barındırmak çok kolaydır. Hızlı başlangıç için depoyu klonlayın ve servisleri docker compose ile başlatın:
```sh
git clone https://github.com/lmnr-ai/lmnr
cd lmnr
docker compose up -d
```

Bu, yığının hafif ama tüm özelliklere sahip bir sürümünü ayağa kaldırır. Hızlı başlangıç
veya hafif kullanım için uygundur. Arayüze tarayıcınızda http://localhost:5667 adresinden erişebilirsiniz.

SDK'yı da `baseUrl` ve doğru portlarla düzgün yapılandırmanız gerekir. [Kendi sunucuda barındırma kılavuzuna](https://laminar.sh/docs/hosting-options#self-hosted-docker-compose) bakın.

Üretim ortamı için [yönetilen platformumuzu](https://laminar.sh) veya `docker compose -f docker-compose-full.yml up -d` kullanmanızı öneririz.

#### Mevcut self-hosted kurulumları yükseltme

ClickHouse yapılandırması, tek düğümlü bir kurulum için yararlı olmayan dahili telemetri günlüklerini kapatır
ve sorgu ile hata günlüklerini üç gün boyunca tutar.
Bu değişikliği çektikten sonra yapılandırmanın uygulanması için ClickHouse konteynerini yeniden oluşturun.
Aşağıdaki örnekler `docker-compose.yml` kullanır; dağıtımınız farklı bir Compose dosyası kullanıyorsa
o dosyayı `-f` ile geçirin:

```sh
docker compose up -d --force-recreate clickhouse
```

Bir sistem günlüğünü kapatmak yeni yazmaları durdurur ancak mevcut tabloyu temizlemez.
Tablo yapısını koruyarak disk alanını geri kazanmak için ClickHouse yeniden başladıktan sonra
kapatılan günlük tablolarını truncate edin:

```sh
docker compose exec -T clickhouse clickhouse-client --multiquery <<'SQL'
TRUNCATE TABLE IF EXISTS system.trace_log;
TRUNCATE TABLE IF EXISTS system.text_log;
TRUNCATE TABLE IF EXISTS system.part_log;
TRUNCATE TABLE IF EXISTS system.metric_log;
TRUNCATE TABLE IF EXISTS system.asynchronous_metric_log;
TRUNCATE TABLE IF EXISTS system.background_schedule_pool_log;
TRUNCATE TABLE IF EXISTS system.query_metric_log;
TRUNCATE TABLE IF EXISTS system.query_thread_log;
TRUNCATE TABLE IF EXISTS system.query_views_log;
TRUNCATE TABLE IF EXISTS system.session_log;
TRUNCATE TABLE IF EXISTS system.crash_log;
TRUNCATE TABLE IF EXISTS system.opentelemetry_span_log;
TRUNCATE TABLE IF EXISTS system.zookeeper_log;
TRUNCATE TABLE IF EXISTS system.blob_storage_log;
TRUNCATE TABLE IF EXISTS system.processors_profile_log;
TRUNCATE TABLE IF EXISTS system.asynchronous_insert_log;
SQL
```

ClickHouse yeni TTL'yi mevcut bir `query_log` veya `error_log` tablosuna uyguladığında,
önceki tabloyu `query_log_0` gibi sayısal bir sonek ile yeniden adlandırabilir.
Geçmiş verilerini de geri kazanmak istiyorsanız, silmeden önce sonekli tabloları inceleyin.

### LLM sağlayıcısını yapılandırma (isteğe bağlı)

Frontend AI özellikleri (chat-with-trace, SQL-with-AI) ve sunucu tarafı AI worker'ları bir LLM sağlayıcısı gerektirir. Depo kökündeki `.env` dosyanızda birini yapılandırın.

Aşağıdaki sağlayıcı kurulumlarından birini seçin. `LLM_MODEL_SMALL|MEDIUM|LARGE` isteğe bağlıdır — ayarlanmadığında sağlayıcıya özgü varsayılanlar geçerlidir. `LLM_DEFAULT_HEADERS_JSON`, statik başlık gerektiren herhangi bir sağlayıcı veya ağ geçidi için isteğe bağlıdır.

```sh
# Optional for any provider/gateway that requires static headers
# LLM_DEFAULT_HEADERS_JSON='{"X-Gateway-Tenant":"tenant"}'

# Option A: Gemini
LLM_PROVIDER=gemini
LLM_API_KEY=your_gemini_key

# Option B: OpenAI (or any OpenAI-compatible gateway such as LiteLLM, OpenRouter, vLLM)
LLM_PROVIDER=openai
# LLM_BASE_URL=http://localhost:4000   # optional, for OpenAI-compatible gateways
LLM_API_KEY=your_openai_key

# Option C: AWS Bedrock (Anthropic Claude). Uses AWS credentials instead of LLM_API_KEY.
LLM_PROVIDER=bedrock
AWS_ACCESS_KEY_ID=...
AWS_SECRET_ACCESS_KEY=...
AWS_REGION=us-east-1

# Option D: Azure AI Foundry. One resource serves three API shapes; pick the one
# matching your deployment. Model ids are deployment names, so set LLM_MODEL_*
# unless your deployments are named after the models.
#   azure_chat_completions -> <resource>.services.ai.azure.com/openai/v1/chat/completions
#   azure_responses        -> <resource>.services.ai.azure.com/openai/v1/responses
#   azure_anthropic        -> <resource>.services.ai.azure.com/anthropic/v1/messages (Claude)
LLM_PROVIDER=azure_chat_completions
LLM_API_KEY=your_azure_key
AZURE_RESOURCE_ID=your_resource_name   # or AZURE_BASE_URL for private endpoints
# AZURE_API_VERSION=preview            # optional; only for resources that require it
```

### Özel Postgres şeması (isteğe bağlı)

Varsayılan olarak Laminar `public` şemasını kullanır. Farklı bir şemayı hedeflemek için (ör.
paylaşılan bir Postgres örneğinde diğer servislerle birlikte dağıtırken), hem frontend hem de app-server için
aynı değeri ayarlayın:

```sh
POSTGRES_SCHEMA=laminar
# Set to false if the schema is pre-provisioned or the DB role lacks CREATE.
# POSTGRES_CREATE_SCHEMA=true
```

Şema, bağlantının `search_path` değeri olarak uygulanır; böylece tüm tablolar, yabancı
anahtarlar ve migration'lar onu hedefler. public olmayan bir şema ayarlandığında frontend
migration'ları da paylaşılan `drizzle` şeması yerine o şemanın içinde (`<schema>.__drizzle_migrations`)
izler. Laminar'ı aynı veritabanında Drizzle ile yönetilen başka bir servisle birlikte çalıştırmanın
yine de elle müdahale gerektirebileceğini unutmayın; çünkü Drizzle'ın migration günlüğü şema başına sürümlenir.

### Postgres varlıklarına SQL erişimi (isteğe bağlı)

Bazı SQL tabloları Postgres'ten canlı okunur: `signals`, `evaluations` ve `datasets`,
ayrıca `signal_events`, `evaluation_datapoints`
ve `dataset_datapoints` üzerindeki signal, evaluation ve dataset adları.
ClickHouse bunları, `.env` dosyanızda şu ikisini de ayarlayana kadar kapalı olan özel bir salt okunur rol üzerinden okur:

```sh
CLICKHOUSE_POSTGRES_USER=clickhouse_ro
CLICKHOUSE_POSTGRES_PASSWORD=<choose a strong password>
```

Açılışta frontend bu rol yoksa oluşturur ve yalnızca ihtiyaç duyduğu sütunlara `SELECT` izni verir. Özel
bir rol kullanın: frontend uygulamanın kendi Postgres kullanıcısını veya ayrıcalıklı bir rolü kullanmayı reddeder. Bunlar olmadan o tablolar ve sütunlar hata döndürür. Postgres
compose `postgres` servisi değilse, ClickHouse sunucusunun ona ulaştığı şekilde `CLICKHOUSE_POSTGRES_HOST` /
`CLICKHOUSE_POSTGRES_PORT` değerlerini de ayarlayın.

#### Harici olarak yönetilen Postgres rolü

Frontend, `CLICKHOUSE_POSTGRES_USER` rolünün zaten var olup olmadığını denetler. Mevcut
özel bir rol için rol oluşturmayı, parola değişikliklerini, rol ayarlarını
ve veritabanı `CONNECT` izinlerini atlar. Migration'lardan sonra şema `USAGE`, sütun düzeyinde
`SELECT` izinleri ve SELECT RLS politikalarını yine uygular ve sağlanan kimlik bilgileriyle
ClickHouse'un `pg` veritabanını yapılandırır. Ek bir ortam
değişkeni gerekmez. Rol yoksa frontend onu eskisi gibi oluşturur.

Girişi Terraform veya bir veritabanı yöneticisi üzerinden yönetmek için, frontend'i başlatmadan önce
`LOGIN`, hedef veritabanında `CONNECT`,
`statement_timeout` (normalde `15s`) ve `CONNECTION LIMIT` (normalde `24`; her
ClickHouse sunucusu ad sözlükleri için en fazla 6, tablo
okumaları için en fazla 16 bağlantı tutar; birden fazla ClickHouse replikası çalıştırıyorsanız bu değeri yükseltin) ile oluşturun. Frontend,
mevcut rollere `CLICKHOUSE_POSTGRES_STATEMENT_TIMEOUT` uygulamaz.
Mevcut bir rolün `CONNECTION LIMIT` değeri daha düşükse bunu
`CLICKHOUSE_POSTGRES_CONNECTION_LIMIT` (varsayılan `24`) değerine yükseltir ve asla
düşürmez; böylece daha fazla replika için ayarlanmış daha yüksek bir limit korunur. Girişinin
rolü değiştirmesine izin yoksa bir uyarı günlüğe yazar; `ALTER ROLE` komutunu kendiniz çalıştırın. Limiti
düşürmek için değişkeni yeni değere ayarlayın ve `ALTER ROLE` komutunu kendiniz çalıştırın; ClickHouse'un
daha az bağlantı açması için `clickhouse-profiles-config.xml` içindeki `<profiles><default>` altında
`postgresql_connection_pool_size` (varsayılan `16`) değerini de ayarlayın
(havuz artı 6, limite sığmalıdır). Uygulamanın
girişini veya `SUPERUSER`, `BYPASSRLS` ya da `CREATEROLE` yetkisine sahip bir rolü yeniden kullanmayın. Frontend'in
migration girişi, şema/tablo izinlerini ve RLS politikalarını uygulamak için şemanın ve açığa çıkan tabloların
sahibi olmalı veya sahipliği miras almalıdır.

Özelliği etkinleştirmeden önce kimlik bilgilerini, gerekli okumaları ve ClickHouse
sunucusundan bağlanabilirliği doğrulayın ve staging ortamında bir ClickHouse yeniden başlatmasını test edin.
PostgreSQL veritabanı motoru, ClickHouse'un başlatma bağımlılığı olmaya devam eder.
Harici parolayı döndürdükten sonra `CLICKHOUSE_POSTGRES_PASSWORD` değerini güncelleyin ve
frontend'i yeniden başlatın; böylece `pg` yeni kimlik bilgileriyle yeniden oluşturulur. Mevcut
rollerde bu değişkeni değiştirmek Postgres'teki parolayı değiştirmez; parolayı
girişin sahibi olan sistem üzerinden döndürün. Ayarlanmamış kimlik bilgileri yine `pg` veritabanını düşürür.

## Kullanım telemetrisi

Self-hosted dağıtımlar Laminar'a her 6 saatte bir kullanım raporu gönderir: Laminar sürümü ve ortamı, tablo başına satır sayıları, hangi özelliklerin etkin olduğu, kurumsal lisans durumu ve deneme tarihleri ile örneğin kullanıcılarının e-posta alan adları (örneğin `acme.com`, asla tam adresler değil). Trace'leri, prompt'ları veya diğer içeriği asla içermez ve kaynak IP saklanmaz. Vazgeçmek için `.env` dosyanızda `LAMINAR_TELEMETRY_DISABLED=true` ayarlayın.

Yayımlanan Docker Compose yığınları için değişkeni depo kökündeki `.env` dosyasında ayarlayın ve frontend konteynerini yeniden oluşturun. Elle çalıştırılan bir frontend veya Helm dağıtımı için bunu frontend işlem veya pod ortamında ayarlayın.

## Katkıda bulunma

Laminar'ı yerelde çalıştırmak ve derlemek veya docker compose dosyaları hakkında daha fazla bilgi edinmek için
[Katkıda bulunma](/CONTRIBUTING.md) kılavuzunu izleyin.

## TS hızlı başlangıç

Önce [bir proje oluşturun](https://laminar.sh/projects) ve bir proje API anahtarı üretin. Ardından,

```sh
npm add @lmnr-ai/lmnr
```

Bu, Laminar TS SDK'sını ve tüm enstrümantasyon paketlerini (OpenAI, Anthropic, LangChain ...) yükler

LLM çağrılarını izlemeye başlamak için yalnızca şunu ekleyin
```typescript
import { Laminar } from '@lmnr-ai/lmnr';
Laminar.initialize({ projectApiKey: process.env.LMNR_PROJECT_API_KEY });
```

Fonksiyonların girdilerini / çıktılarını izlemek için `observe` sarmalayıcısını kullanın.

```typescript
import { OpenAI } from 'openai';
import { observe } from '@lmnr-ai/lmnr';

const client = new OpenAI({ apiKey: process.env.OPENAI_API_KEY });

const poemWriter = observe({name: 'poemWriter'}, async (topic) => {
  const response = await client.chat.completions.create({
    model: "gpt-4o-mini",
    messages: [{ role: "user", content: `write a poem about ${topic}` }],
  });
  return response.choices[0].message.content;
});

await poemWriter();
```

## Python hızlı başlangıç

Önce [bir proje oluşturun](https://laminar.sh/projects) ve bir proje API anahtarı üretin. Ardından,

```sh
pip install --upgrade 'lmnr[all]'
```
Bu, Laminar Python SDK'sını ve tüm enstrümantasyon paketlerini yükler. Tüm enstrümanların listesine [buradan](https://laminar.sh/docs/tracing/integrations/overview) bakın


LLM çağrılarını izlemeye başlamak için yalnızca şunu ekleyin
```python
from lmnr import Laminar
Laminar.initialize(project_api_key="<LMNR_PROJECT_API_KEY>")
```

Fonksiyonların girdilerini / çıktılarını izlemek için `@observe()` dekoratörünü kullanın.

```python
import os
from openai import OpenAI

from lmnr import observe, Laminar
Laminar.initialize(project_api_key="<LMNR_PROJECT_API_KEY>")

client = OpenAI(api_key=os.environ["OPENAI_API_KEY"])

@observe()  # annotate all functions you want to trace
def poem_writer(topic):
    response = client.chat.completions.create(
        model="gpt-4o",
        messages=[
            {"role": "user", "content": f"write a poem about {topic}"},
        ],
    )
    poem = response.choices[0].message.content
    return poem

if __name__ == "__main__":
    print(poem_writer(topic="laminar flow"))
```

## İstemci kütüphaneleri

Kodunuzu nasıl enstrümante edeceğiniz hakkında daha fazla bilgi için istemci kütüphanelerimize bakın:

 <a href="https://www.npmjs.com/package/@lmnr-ai/lmnr"> ![NPM sürümü](https://img.shields.io/npm/v/%40lmnr-ai%2Flmnr?label=lmnr&logo=npm&logoColor=CB3837) </a>
 <a href="https://pypi.org/project/lmnr/"> ![PyPI - Sürüm](https://img.shields.io/pypi/v/lmnr?label=lmnr&logo=pypi&logoColor=3775A9) </a>
