// S05 · Moteur local de synthèse, programme séparé du carnet comme zveno-whisper.
// Lié aux bibliothèques statiques de llama.cpp. Aucun réseau, aucun fichier écrit.
// Entrée par requête : nombre d'octets, LF, puis la consigne et le verbatim numéroté en UTF-8.
// Sortie par ligne : µs murales, µs CPU cumulées, pic RSS en Kio, tabulation, JSON.
#include <llama.h>

#include <chrono>
#include <cstdint>
#include <ctime>
#include <iostream>
#include <memory>
#include <string>
#include <sys/resource.h>
#include <vector>

#pragma GCC diagnostic ignored "-Wdeprecated-declarations"

using Clock = std::chrono::steady_clock;

constexpr int N_CTX = 8192;
constexpr int MAX_TOKENS = 1024;
constexpr int MAX_BYTES = 68 * 1024; // consigne comprise

// Début de toute demande : « CONSIGNE n », LF, puis n octets écrits par le carnet. Le moteur ne
// contient aucun texte pour le modèle : ils sont tous dans crates/zveno-i18n.
static const std::string INSTRUCTION = "CONSIGNE ";

// Même forme que le schéma de tools/synthesis_window.py. Espaces bornés mais assez larges
// pour l'indentation naturelle du modèle : trop serrés, il ferme la liste sans rien relever.
// De une à huit preuves par élément, comme MAX_EVIDENCE du cœur, qui refuse le reste.
static const char *GRAMMAR = R"(root ::= "{" ws "\"propositions\"" ws ":" ws "[" ws items? ws "]" ws "}"
items ::= item (ws "," ws item)*
item ::= "{" ws "\"type\"" ws ":" ws kind ws "," ws "\"texte\"" ws ":" ws string ws "," ws "\"preuves\"" ws ":" ws "[" ws nums ws "]" ws "}"
kind ::= "\"decision\"" | "\"action\"" | "\"question_ouverte\""
string ::= "\"" char* "\""
char ::= [^"\\\x00-\x1F] | "\\" ["\\/bfnrt]
nums ::= num (ws "," ws num){0,7}
num ::= [1-9] [0-9]? [0-9]? [0-9]? [0-9]? [0-9]?
ws ::= [ \t\n]{0,16}
)";

// L01 · Rattrapage : résumé court des dernières minutes et points utiles pour reprendre le fil.
// Demandé par une première ligne « MODE rattrapage » que seul le carnet écrit : le verbatim
// arrive ensuite en lignes numérotées « [n] … » et ne peut pas la produire.
static const char *CATCHUP_MODE = "MODE rattrapage\n";
static const char *CATCHUP_GRAMMAR = R"(root ::= "{" ws "\"resume\"" ws ":" ws string ws "," ws "\"points\"" ws ":" ws "[" ws items? ws "]" ws "}"
items ::= item (ws "," ws item)*
item ::= "{" ws "\"type\"" ws ":" ws kind ws "," ws "\"texte\"" ws ":" ws string ws "," ws "\"preuves\"" ws ":" ws "[" ws nums ws "]" ws "}"
kind ::= "\"decision\"" | "\"action\"" | "\"question_ouverte\"" | "\"point\""
string ::= "\"" char* "\""
char ::= [^"\\\x00-\x1F] | "\\" ["\\/bfnrt]
nums ::= num (ws "," ws num){0,7}
num ::= [1-9] [0-9]? [0-9]? [0-9]? [0-9]? [0-9]?
ws ::= [ \t\n]{0,16}
)";

// L02 · Question libre sur la réunion : « MODE question », puis la question, puis le verbatim.
static const char *QUESTION_MODE = "MODE question\n";
static const char *QUESTION_GRAMMAR = R"(root ::= "{" ws "\"reponse\"" ws ":" ws string ws "," ws "\"preuves\"" ws ":" ws "[" ws nums? ws "]" ws "}"
string ::= "\"" char* "\""
char ::= [^"\\\x00-\x1F] | "\\" ["\\/bfnrt]
nums ::= num (ws "," ws num){0,7}
num ::= [1-9] [0-9]? [0-9]? [0-9]? [0-9]? [0-9]?
ws ::= [ \t\n]{0,16}
)";

static void report(Clock::time_point start, std::string text) {
    auto us = std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - start);
    rusage usage{};
    getrusage(RUSAGE_SELF, &usage);
    for (char &c : text) {
        if (c == '\n' || c == '\r' || c == '\t') c = ' ';
    }
    std::cout << us.count() << '\t' << std::clock() * 1000000LL / CLOCKS_PER_SEC << '\t'
              << usage.ru_maxrss << '\t' << text << std::endl;
}

static bool tokenize(const llama_vocab *vocab, const std::string &text, bool special,
                     std::vector<llama_token> &out) {
    int n = -llama_tokenize(vocab, text.data(), text.size(), nullptr, 0, false, special);
    if (n <= 0) return text.empty();
    size_t at = out.size();
    out.resize(at + n);
    return llama_tokenize(vocab, text.data(), text.size(), out.data() + at, n, false,
                          special) == n;
}

int main(int argc, char **argv) {
    bool gpu = false;
    for (int i = 2; i < argc; ++i) {
        if (std::string(argv[i]) == "--gpu") gpu = true;
        else argc = 0;
    }
    if (argc < 2) {
        std::cerr << "Usage : zveno_llama modele.gguf [--gpu]\n";
        return 2;
    }
    auto start = Clock::now();
    llama_backend_init();
    auto mp = llama_model_default_params();
    mp.n_gpu_layers = gpu ? 999 : 0;
    std::unique_ptr<llama_model, decltype(&llama_model_free)> model(
        llama_model_load_from_file(argv[1], mp), &llama_model_free);
    if (!model) return 3;
    auto cp = llama_context_default_params();
    cp.n_ctx = N_CTX;
    cp.n_batch = N_CTX;
    cp.n_threads = 6;
    cp.n_threads_batch = 6;
    std::unique_ptr<llama_context, decltype(&llama_free)> ctx(
        llama_init_from_model(model.get(), cp), &llama_free);
    if (!ctx) return 3;
    const llama_vocab *vocab = llama_model_get_vocab(model.get());
    // Un modèle à réflexion ouvre sa réponse par <think> : la grammaire l'en empêche.
    const char *tmpl = llama_model_chat_template(model.get(), nullptr);
    const bool think = tmpl && std::string(tmpl).find("<think>") != std::string::npos;
    std::unique_ptr<llama_sampler, decltype(&llama_sampler_free)> sampler(
        llama_sampler_chain_init(llama_sampler_chain_default_params()), &llama_sampler_free);
    llama_sampler *grammar = llama_sampler_init_grammar(vocab, GRAMMAR, "root");
    if (!grammar) return 3;
    llama_sampler_chain_add(sampler.get(), grammar);
    llama_sampler_chain_add(sampler.get(), llama_sampler_init_greedy());
    std::unique_ptr<llama_sampler, decltype(&llama_sampler_free)> catchup(
        llama_sampler_chain_init(llama_sampler_chain_default_params()), &llama_sampler_free);
    llama_sampler *catchup_grammar = llama_sampler_init_grammar(vocab, CATCHUP_GRAMMAR, "root");
    if (!catchup_grammar) return 3;
    llama_sampler_chain_add(catchup.get(), catchup_grammar);
    llama_sampler_chain_add(catchup.get(), llama_sampler_init_greedy());
    std::unique_ptr<llama_sampler, decltype(&llama_sampler_free)> asking(
        llama_sampler_chain_init(llama_sampler_chain_default_params()), &llama_sampler_free);
    llama_sampler *question_grammar = llama_sampler_init_grammar(vocab, QUESTION_GRAMMAR, "root");
    if (!question_grammar) return 3;
    llama_sampler_chain_add(asking.get(), question_grammar);
    llama_sampler_chain_add(asking.get(), llama_sampler_init_greedy());
    report(start, "ready");

    int bytes;
    while (std::cin >> bytes) {
        if (bytes < 1 || bytes > MAX_BYTES || std::cin.get() != '\n') {
            std::cerr << "En-tête invalide\n";
            return 4;
        }
        std::string body(bytes, '\0');
        if (!std::cin.read(body.data(), bytes)) {
            std::cerr << "Verbatim tronqué\n";
            return 5;
        }
        start = Clock::now();
        const size_t line = body.find('\n');
        size_t length = 0;
        if (line != std::string::npos && body.rfind(INSTRUCTION, 0) == 0) {
            for (size_t i = INSTRUCTION.size(); i < line; ++i) {
                if (body[i] < '0' || body[i] > '9' || length > MAX_BYTES) { length = 0; break; }
                length = length * 10 + (body[i] - '0');
            }
        }
        if (length == 0 || length > body.size() - line - 1) {
            std::cerr << "Consigne absente\n";
            return 4;
        }
        const std::string instruction = body.substr(line + 1, length);
        body.erase(0, line + 1 + length);
        const bool catching_up = body.rfind(CATCHUP_MODE, 0) == 0;
        const bool question = body.rfind(QUESTION_MODE, 0) == 0;
        if (catching_up) body.erase(0, std::string(CATCHUP_MODE).size());
        if (question) body.erase(0, std::string(QUESTION_MODE).size());
        llama_sampler *chain = catching_up ? catchup.get() : question ? asking.get() : sampler.get();
        std::vector<llama_token> prompt;
        // Seul le gabarit interprète les balises. Le verbatim reste du texte ordinaire.
        bool ok = tokenize(vocab, std::string("<|im_start|>system\n") +
                                      instruction +
                                      "<|im_end|>\n<|im_start|>user\n", true, prompt) &&
                  tokenize(vocab, body, false, prompt) &&
                  tokenize(vocab, std::string("<|im_end|>\n<|im_start|>assistant\n") +
                                      (think ? "<think>\n\n</think>\n\n" : ""), true, prompt);
        if (!ok || prompt.size() + MAX_TOKENS > N_CTX) {
            report(start, "{\"erreur\":\"fenêtre trop longue\"}");
            continue;
        }
        llama_memory_clear(llama_get_memory(ctx.get()), true);
        llama_sampler_reset(chain);
        if (llama_decode(ctx.get(), llama_batch_get_one(prompt.data(), prompt.size())) != 0) {
            return 6;
        }
        std::string text;
        for (int i = 0; i < MAX_TOKENS; ++i) {
            llama_token token = llama_sampler_sample(chain, ctx.get(), -1);
            if (llama_vocab_is_eog(vocab, token)) break;
            char piece[256];
            int n = llama_token_to_piece(vocab, token, piece, sizeof piece, 0, false);
            if (n < 0) return 6;
            text.append(piece, n);
            if (llama_decode(ctx.get(), llama_batch_get_one(&token, 1)) != 0) return 6;
        }
        report(start, text);
    }
    return std::cin.eof() ? 0 : 7;
}
