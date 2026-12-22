// T02 · sonde Linux isolée du carnet, liée aux bibliothèques locales du banc P03.
// Entrée par phrase : langue, espace, nombre de trames, LF, puis PCM s16le mono à 16 kHz.
#include <whisper.h>
#ifdef CARNET_VULKAN
#include <ggml-backend.h>
#endif

#include <chrono>
#include <cstdint>
#include <ctime>
#include <iostream>
#include <memory>
#include <string>
#include <sys/resource.h>
#include <vector>

using Clock = std::chrono::steady_clock;

static void report(Clock::time_point start, std::string text) {
    auto us = std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - start);
    rusage usage{};
    getrusage(RUSAGE_SELF, &usage);
    for (char &c : text) {
        if (c == '\n' || c == '\r' || c == '\t') c = ' ';
    }
    // Horloge murale de la requête, temps CPU cumulé et pic RSS du processus.
    std::cout << us.count() << '\t' << std::clock() * 1000000LL / CLOCKS_PER_SEC
              << '\t' << usage.ru_maxrss << '\t' << text << std::endl;
}

int main(int argc, char **argv) {
    bool initial = false, longer = false, gpu = false, full = false, live = false;
    for (int i = 2; i < argc; ++i) {
        const std::string flag = argv[i];
        if (flag == "--initial" && !longer && !live) initial = true;
        else if (flag == "--context-512" && !initial && !full && !live) longer = true;
        // Contexte complet de 30 s, comme à l'entraînement : plus lent, sans troncature.
        else if (flag == "--full-context" && !longer && !live) full = true;
        else if (flag == "--carnet" && !initial && !longer && !full) live = true;
        // T02 élargie : GPU intégré par le backend compilé (Vulkan), sinon CPU seul.
        else if (flag == "--gpu") gpu = true;
        else argc = 0;
    }
    if (argc < 2) {
        std::cerr << "Usage : whisper_bench modele.ggml [--initial|--context-512|--full-context|--carnet] [--gpu]\n";
        return 2;
    }
    auto cp = whisper_context_default_params();
    cp.use_gpu = gpu;
#ifdef CARNET_VULKAN
    // Sans carte, whisper.cpp peut continuer silencieusement sur CPU. Rendre
    // le repli explicite dans le carnet, sans modifier les sondes historiques.
    if (live && gpu && !ggml_backend_dev_by_type(GGML_BACKEND_DEVICE_TYPE_GPU) &&
        !ggml_backend_dev_by_type(GGML_BACKEND_DEVICE_TYPE_IGPU)) {
        std::cerr << "Aucune carte graphique disponible pour Whisper\n";
        return 3;
    }
#endif
    auto start = Clock::now();
    std::unique_ptr<whisper_context, decltype(&whisper_free)> ctx(
        whisper_init_from_file_with_params(argv[1], cp), &whisper_free);
    if (!ctx) return 3;
    report(start, "ready");

    std::string lang;
    while (std::cin >> lang) {
        int frames;
        if ((lang != "fr" && lang != "en") || !(std::cin >> frames) ||
            frames < 1 || frames > 20 * WHISPER_SAMPLE_RATE || std::cin.get() != '\n') {
            std::cerr << "En-tête de phrase invalide\n";
            return 4;
        }
        std::vector<int16_t> pcm(frames);
        if (!std::cin.read(reinterpret_cast<char *>(pcm.data()), frames * sizeof(int16_t))) {
            std::cerr << "Bloc PCM tronqué\n";
            return 5;
        }
        start = Clock::now();
        std::vector<float> audio(frames);
        for (int i = 0; i < frames; ++i) audio[i] = pcm[i] / 32768.0f;
        auto params = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
        params.n_threads = 8;
        params.language = lang.c_str();
        params.no_context = true;
        // T03 récupère tous les segments de la fenêtre. Un segment unique limité
        // à 32 jetons omet la fin des phrases longues. Garder la sonde T02 inchangée.
        params.single_segment = !live;
        // Les jetons temporels permettent à Whisper de détecter la fin de l'extrait.
        // Le plafond borne le coût si le décodeur répète encore la même phrase.
        params.no_timestamps = initial;
        params.max_tokens = (initial || live) ? 0 : 32;
        params.print_progress = false;
        params.print_realtime = false;
        params.print_timestamps = false;
        params.greedy.best_of = 1;
        params.temperature_inc = 0.0f;
        // 320 échantillons par pas de 20 ms, arrondi supérieur à un multiple de 32 pas.
        constexpr int group = 32 * (WHISPER_SAMPLE_RATE / 50);
        params.audio_ctx = ((frames + group - 1) / group) * 32;
        if (longer && params.audio_ctx < 512) params.audio_ctx = 512;
        if (full || live) params.audio_ctx = 0;
        if (whisper_full(ctx.get(), params, audio.data(), frames) != 0) return 6;
        std::string text;
        for (int i = 0; i < whisper_full_n_segments(ctx.get()); ++i) {
            text += whisper_full_get_segment_text(ctx.get(), i);
        }
        report(start, text);
    }
    return std::cin.eof() ? 0 : 7;
}
