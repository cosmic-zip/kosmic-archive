# Kosmic Archive


![Markdown Logo](misc/3.png)

Selfhosted internet archive software alternative, build for cool folks

How to install and use

Run cargo build --release, or check the misc/ folder where a prebuilt binary is available. There is only one step before running: pass one of the following arguments:

This server never accesses the filesystem directly; instead, it uses an index built from the filesystem and stores it in a SQLite database. Files, folders, and special folders inside the root called collections are used in the search endpoint.
Plaintext

--create-index  Create the index and exit
--run--index    Create the index and run at the same time
--root          Define the root folder (default: /srv/archive; can be a symlink)
--addr          Define the listen address (default: 0.0.0.0:8080)

This server has no authentication system. While Rust mitigates many classes of memory bugs and exploits, it does not prevent unauthorized access—so if you want to expose it to the internet, run it with Docker Compose behind Nginx using this configuration:


```config
# nginx config
# Rate limiting zone for kosmic server (Leaky bucket: 20 req/s, burst 20)
limit_req_zone $binary_remote_addr zone=postgrest_limit:10m rate=20r/s;
```


## Hello world! I'm cosmic!
#### KOSMIC_ARCHIVE

Hello world! I'm cosmic and welcome to my archive. Here we save a lot of what the internet used to be: a free space to share cool things, no gurus, no ads, no CEOs, no social media + AI doom slop, only people having fun!

    $ whoami
    status: Employed
    I/O: running
    instagram: @cassandradblovelace
    about:
    
    I have solid experience in backend development, 
    blockchain (especially Solana), cybersecurity
    applications, Linux, and DevSecOps. I have been 
    working since 2018 on vulnerability reporting (SQLi,
    XSS), contributing to the security of various systems.
    

    I developed minimalist Linux distributions using 
    Buildroot, focusing on specific hardware such as
    managed routers (OrangePi) and SBCs. I maintain a 
    small technical wiki, TheNetrunnerGuide, with
    advanced content on development, security, hacking, 
    tech culture, and operating systems. Currently,
    I am seeking opportunities in Infrastructure, SecOps, 
    offensive security, Purple Team, SOC, and
    related areas.

The archive is mostly Portuguese and English, but not limited to them. Many songs from the MAIDs are Russian, and you can also find songs and memes from anywhere in the world. We have ROMs, music, books, EPUBs, software, from ancient textures and tiles to modern memes and remixes.

There are many questions about the archive. The most important one is: this archive uses downloaded files from myself and other archives. I can't remember all of them, so the credits go to them. Also, many ODs have just vanished, and their content can be found here. There is a clear warning about dumps: their content may hide harmful material, please report any you may find!


![Markdown Logo](misc/2.png)
![Markdown Logo](misc/1.png)


Is it, enjoy UwU