using System;
using System.IO;
using System.Reflection;
using System.Diagnostics;
using System.Globalization;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Markup;
using System.Runtime.InteropServices;
using Microsoft.Win32;

[assembly:System.Runtime.Versioning.TargetFramework(".NETFramework,Version=v4.8")]

static class Setup {
    static readonly string Folder = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"Programs","DashLauncher");
    static readonly string Exe = Path.Combine(Folder,"DASH.exe");
    static readonly string Menu = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs),"DASH.lnk");
    static readonly string Desktop = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),"DASH.lnk");
    const string Key = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\DashLauncher";
    static void Link(string path) {
        dynamic shell=Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
        dynamic link=shell.CreateShortcut(path);
        link.TargetPath=Exe; link.WorkingDirectory=Folder; link.Save();
    }
    static void Extract(string target, string resource="DASH.exe", bool replace=false) {
        string tmp=target+"."+Guid.NewGuid().ToString("N");
        using(var src=Assembly.GetExecutingAssembly().GetManifestResourceStream(resource)) {
            if(src==null) throw new InvalidDataException(resource);
            var dst=new FileStream(tmp,FileMode.CreateNew,FileAccess.Write);
            try {
                using(dst) src.CopyTo(dst);
                if(replace && File.Exists(target)) File.Replace(tmp,target,null); else File.Move(tmp,target);
            } finally {File.Delete(tmp);}
        }
    }
    static void StopRunningDash() {
        foreach(var p in Process.GetProcessesByName("DASH")) {
            bool stillOpen=false;
            try {
                if(String.Equals(p.MainModule.FileName,Exe,StringComparison.OrdinalIgnoreCase)) {
                    p.CloseMainWindow();
                    stillOpen=!p.WaitForExit(3000);
                }
            } catch {}
            finally { p.Dispose(); }
            if(stillOpen) throw new IOException("DASH ещё работает. Дождитесь завершения текущей задачи.");
        }
    }
    static void Remove(){
        StopRunningDash();
        File.Delete(Exe);
        foreach(string path in new[]{Menu,Desktop}) if(File.Exists(path)) {
            dynamic shell=Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
            if(String.Equals((string)shell.CreateShortcut(path).TargetPath,Exe,StringComparison.OrdinalIgnoreCase)) File.Delete(path);
        }
        Registry.CurrentUser.DeleteSubKeyTree(Key,false);
        var remover=Path.Combine(Folder,"Remove.exe");
        if(!String.Equals(remover,Assembly.GetExecutingAssembly().Location,StringComparison.OrdinalIgnoreCase)){
            File.Delete(remover);
            return;
        }
        // The confirmation window can remain open indefinitely. Wait for this
        // process and leave a new installation's uninstaller alone.
        int pid;
        using(var self=Process.GetCurrentProcess()) pid=self.Id;
        var cleanup="$owner=Get-Process -Id "+pid+" -ErrorAction SilentlyContinue; "+
            "if($owner){$owner.WaitForExit()}; "+
            "$dir=Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs\\DashLauncher'; "+
            "$file=Get-Item -LiteralPath (Join-Path $dir 'Remove.exe') -ErrorAction SilentlyContinue; "+
            "if($file.LastWriteTimeUtc.Ticks -eq "+File.GetLastWriteTimeUtc(remover).Ticks+
            " -and !(Test-Path -LiteralPath (Join-Path $dir 'DASH.exe'))){Remove-Item -LiteralPath $file.FullName}";
        var start=new ProcessStartInfo(Path.Combine(Environment.SystemDirectory,@"WindowsPowerShell\v1.0\powershell.exe"),
            "-NoProfile -NonInteractive -Command \""+cleanup+"\""){UseShellExecute=false,CreateNoWindow=true};
        Process.Start(start);
    }

    static void Register() {
        using(var reg=Registry.CurrentUser.CreateSubKey(Key)){
            reg.SetValue("DisplayName","DASH");
            reg.SetValue("DisplayIcon",Exe);
            reg.SetValue("DisplayVersion",FileVersionInfo.GetVersionInfo(Exe).FileVersion);
            reg.SetValue("UninstallString","\""+Path.Combine(Folder,"Remove.exe")+"\" --remove");
        }
    }

    static void InstallRemover(string folder) {
        Extract(Path.Combine(folder,"Remove.exe"),"Remove.exe",true);
    }

    static void Install(bool desktop, bool menu) {
        StopRunningDash();
        Directory.CreateDirectory(Folder);
        Extract(Exe,"DASH.exe",true);
        InstallRemover(Folder);
        if(menu) Link(Menu);
        if(desktop) Link(Desktop);
        Register();
    }

    static bool SteamProgress(string line, out string stage, out ulong completed, out ulong total) {
        stage=null;
        completed=total=0;
        // .NET's numeric parser also accepts trailing NULs.
        if(String.IsNullOrEmpty(line) || line.IndexOf('\0')>=0) return false;
        var fields=line.Split(new[]{' '},StringSplitOptions.RemoveEmptyEntries);
        if(fields.Length!=3
            || !ulong.TryParse(fields[1],NumberStyles.None,CultureInfo.InvariantCulture,out completed)
            || !ulong.TryParse(fields[2],NumberStyles.None,CultureInfo.InvariantCulture,out total)
            || completed>total) return false;
        stage=fields[0];
        switch(stage) {
            case "packages": return total<=int.MaxValue; // Legacy 0/0 means preparing.
            case "bytes": return total>0;
            case "unpack": return total>0 && total<=int.MaxValue;
            case "applying": return total==0;
            default: return false;
        }
    }

    static readonly CultureInfo Russian=CultureInfo.GetCultureInfo("ru-RU");
    static string Size(ulong bytes) {
        if(bytes>=1000000000) return (bytes/1000000000m).ToString("F2",Russian)+" ГБ";
        if(bytes>=1000000) return (bytes/1000000m).ToString("F1",Russian)+" МБ";
        if(bytes>=1000) return (bytes/1000)+" КБ";
        return bytes+" Б";
    }

    static string Percent(decimal fraction) {
        if(fraction>0 && fraction<0.001m) return "<0,1%";
        if(fraction>0.999m && fraction<1) return ">99,9%";
        return (fraction*100).ToString("F1",Russian)+"%";
    }

    // DASH owns the download and validation. Its exit code is independent
    // of the already committed launcher installation.
    static bool PrepareSteam(string executable, Action<string,ulong,ulong> progress) {
        try {
            var start=new ProcessStartInfo(executable,"--prepare-steam") {
                WorkingDirectory=Path.GetDirectoryName(executable),
                UseShellExecute=false, CreateNoWindow=true,
                RedirectStandardOutput=true, StandardOutputEncoding=System.Text.Encoding.ASCII
            };
            using(var child=Process.Start(start)) {
                string line;
                while((line=child.StandardOutput.ReadLine())!=null) {
                    string stage;
                    ulong completed,total;
                    if(SteamProgress(line,out stage,out completed,out total)) progress(stage,completed,total);
                }
                child.WaitForExit();
                return child.ExitCode==0;
            }
        } catch(Exception) { return false; }
    }

    // Older launchers also check for updates on every start. Mark only the
    // recovery process so it cannot repeatedly commit this same failed build.
    const string RolledBackVersion = "DASH_ROLLED_BACK_VERSION";
    static readonly string SetupVersion = typeof(Setup).Assembly.GetName().Version.ToString(3);
    static bool RetryBlocked(string version) { return version==SetupVersion; }
    static ProcessStartInfo RecoveryStart(string exe) {
        var start=new ProcessStartInfo(exe){UseShellExecute=false};
        start.EnvironmentVariables[RolledBackVersion]=SetupVersion;
        return start;
    }

    static void ReplaceWithRetry(string source, string target, string backup) {
        for(int i=1;;i++) {
            try {File.Replace(source,target,backup);return;}
            catch(IOException) {
                // Windows may have moved the old executable to the backup
                // before reporting a failure. Never retry over that backup.
                if(i>=30 || File.Exists(backup) || !File.Exists(source) || !File.Exists(target)) throw;
                Thread.Sleep(120);
            }
        }
    }

    static void RestoreBackup(string exe, string backup) {
        if(File.Exists(exe)) ReplaceWithRetry(backup,exe,null);
        else File.Move(backup,exe);
    }

    // Only a live DASH process can commit an upgrade over its inherited pipe.
    static int Upgrade(int pid, string failedVersion) {
        // Fail before extraction and before the ready byte. The caller treats
        // EOF as a failed update and keeps the running launcher open.
        if(RetryBlocked(failedVersion)) return 7;
        using(var parent=Process.GetProcessById(pid)){
            var exe=parent.MainModule.FileName;
            var old=FileVersionInfo.GetVersionInfo(exe);
            if(old.ProductName!="DASH" || old.OriginalFilename!="DASH.exe") return 2;
            var staged=exe+"."+Guid.NewGuid().ToString("N")+".new";
            var backup=staged+".bak";
            try {
                Extract(staged);
                var next=FileVersionInfo.GetVersionInfo(staged);
                if(next.ProductName!="DASH" || next.OriginalFilename!="DASH.exe" || next.FileVersion!=SetupVersion ||
                    new Version(next.FileVersion)<=new Version(old.FileVersion)) return 3;
                using(var output=Console.OpenStandardOutput()){output.WriteByte(1);output.Flush();}
                if(Console.OpenStandardInput().ReadByte()!=1 || !parent.WaitForExit(30000)) return 4;
                bool replaced=false;
                try {
                    ReplaceWithRetry(staged,exe,backup);
                    replaced=true;
                    using(var child=Process.Start(exe)){
                        if(child.WaitForExit(4000) && child.ExitCode!=0)
                            throw new IOException("DASH failed to start");
                    }
                } catch {
                    if(replaced || !File.Exists(exe)) RestoreBackup(exe,backup);
                    Process.Start(RecoveryStart(exe));
                    return replaced?6:5;
                }
                if(String.Equals(exe,Exe,StringComparison.OrdinalIgnoreCase)) {
                    // Refresh only the installed copy, after a successful restart.
                    // If the previous remover is in use, keep it until the next update.
                    try { InstallRemover(Folder); }
                    catch(IOException) {}
                    catch(UnauthorizedAccessException) {}
                    Register();
                }
                File.Delete(backup);
                return 0;
            } finally {File.Delete(staged);}
        }
    }

    [DllImport("dwmapi.dll")]
    static extern int DwmSetWindowAttribute(IntPtr hwnd,int attr,ref int value,int size);

    enum Phase { Choices, Installing, Removing, PreparingSteam, Finished }
    static bool CanClose(Phase phase) {
        return phase!=Phase.Installing && phase!=Phase.Removing;
    }

    internal static Window Create(bool installed, bool removeOnly) {
        Window window;
        using(var xml=Assembly.GetExecutingAssembly().GetManifestResourceStream("Setup.xaml"))
            window=(Window)XamlReader.Load(xml);
        window.SourceInitialized+=delegate {
            int rounded=2;
            DwmSetWindowAttribute(new System.Windows.Interop.WindowInteropHelper(window).Handle,33,ref rounded,4);
        };
        ((FrameworkElement)window.FindName("Header")).MouseLeftButtonDown+=delegate {window.DragMove();};
        var exit=(Button)window.FindName("Exit");
        exit.Click+=delegate {window.Close();};
        window.KeyDown+=(s,e)=>{if(e.Key==System.Windows.Input.Key.Escape)window.Close();};
        var install=(RadioButton)window.FindName("Install");
        var remove=(RadioButton)window.FindName("Remove");
        var next=(Button)window.FindName("Next");
        var links=(StackPanel)window.FindName("Links");
        var hint=(TextBlock)window.FindName("Hint");
        var status=(TextBlock)window.FindName("Status");
        var result=(StackPanel)window.FindName("Result");
        var progress=(ProgressBar)window.FindName("Progress");
        var detail=(TextBlock)window.FindName("Detail");
        var steamOption=(StackPanel)window.FindName("SteamOption");
        var steam=(CheckBox)window.FindName("PrepareSteam");
        var choices=(Grid)window.FindName("Choices");
        var desktop=(CheckBox)window.FindName("Desktop");
        var menu=(CheckBox)window.FindName("StartMenu");
        bool fresh=!installed && !removeOnly;
        bool closed=false;
        var phase=Phase.Choices;
        Action<Phase> setPhase=value=>{
            phase=value;
            exit.IsEnabled=CanClose(phase);
            next.IsEnabled=phase==Phase.Choices || phase==Phase.Finished;
        };
        // Closing the last window ends the background worker. Protect the
        // entire file/shortcut/registry change, including Escape and Alt+F4.
        window.Closing+=(s,e)=>{if(!CanClose(phase))e.Cancel=true;};
        steamOption.Visibility=fresh?Visibility.Visible:Visibility.Collapsed;
        window.Closed+=delegate {closed=true;};
        var dispatcher=window.Dispatcher;
        Action<Action> post=change=>{
            if(!dispatcher.HasShutdownStarted)
                dispatcher.BeginInvoke(new Action(delegate {if(!closed) change();}));
        };
        if(installed){
            ((TextBlock)window.FindName("ActionTitle")).Text="Обновить";
            ((TextBlock)window.FindName("ActionInfo")).Text="Переустановить файлы DASH";
            next.Content="Обновить";
            desktop.IsChecked=File.Exists(Desktop);
            menu.IsChecked=File.Exists(Menu);
        }
        install.IsEnabled=!removeOnly;
        remove.IsEnabled=installed || removeOnly;
        remove.Checked+=delegate{
            steamOption.Visibility=Visibility.Collapsed;
            links.Visibility=Visibility.Collapsed;
            hint.Visibility=Visibility.Visible;
            hint.Text="Удалить DASH с этого компьютера?";
            next.Content="Удалить";
        };
        install.Checked+=delegate{
            steamOption.Visibility=fresh?Visibility.Visible:Visibility.Collapsed;
            links.Visibility=Visibility.Visible;
            hint.Visibility=Visibility.Collapsed;
            next.Content=installed?"Обновить":"Установить";
        };
        if(removeOnly) remove.IsChecked=true;
        next.Click+=delegate{
            if(!next.IsEnabled) return;
            bool uninstall=remove.IsChecked==true;
            bool prepare=fresh && !uninstall && steam.IsChecked==true;
            bool onDesktop=desktop.IsChecked==true, inMenu=menu.IsChecked==true;
            Action<Exception> failed=error=>{
                result.Visibility=Visibility.Collapsed;
                choices.Visibility=Visibility.Visible;
                links.Visibility=uninstall?Visibility.Collapsed:Visibility.Visible;
                hint.Visibility=uninstall?Visibility.Visible:Visibility.Collapsed;
                setPhase(Phase.Choices);
                MessageBox.Show(window,"Закройте DASH и повторите попытку.\n"+error.Message,"DASH");
            };
            try {
                if(phase==Phase.Finished){if(!uninstall)Process.Start(Exe);window.Close();return;}
                setPhase(uninstall?Phase.Removing:Phase.Installing);
                choices.Visibility=links.Visibility=hint.Visibility=Visibility.Collapsed;
                result.Visibility=progress.Visibility=Visibility.Visible;
                status.Text=uninstall?"Удаляем DASH…":installed?"Обновляем DASH…":"Устанавливаем DASH…";
                // Shell shortcuts use STA. All UI updates, including finishing after
                // the optional download, are dispatched without waiting for the UI.
                var worker=new Thread(new ThreadStart(delegate {
                    try {
                        if(uninstall) Remove();
                        else Install(onDesktop,inMenu);
                    } catch(Exception error) {
                        post(delegate {failed(error);});
                        return;
                    }
                    bool ready=false;
                    if(prepare) {
                        post(delegate {
                            setPhase(Phase.PreparingSteam);
                            hint.Text="DASH установлен";
                            hint.Visibility=detail.Visibility=Visibility.Visible;
                            status.Text="Загрузка модуля Steam";
                            detail.Text="Получаем список пакетов…";
                        });
                        ready=PrepareSteam(Exe,(stage,completed,total)=>post(delegate {
                            decimal fraction=total>0?(decimal)completed/total:0m;
                            progress.IsIndeterminate=total==0 || (stage=="packages" && completed==total);
                            progress.Value=(double)fraction;
                            switch(stage) {
                                case "packages":
                                    status.Text=completed==total?"Установка модуля Steam":"Проверка пакетов Steam";
                                    detail.Text=total==0?"Подготавливаем файлы…":
                                        String.Format("Проверено {0} из {1} пакетов",completed,total);
                                    break;
                                case "bytes":
                                    status.Text="Загрузка модуля Steam";
                                    detail.Text=String.Format("Готово {0} из {1}  ·  {2}",Size(completed),Size(total),Percent(fraction));
                                    break;
                                case "unpack":
                                    status.Text="Распаковка модуля Steam";
                                    detail.Text=String.Format("Распаковано {0} из {1} пакетов",completed,total);
                                    break;
                                case "applying":
                                    status.Text="Установка модуля Steam";
                                    detail.Text="Применяем файлы…";
                                    break;
                            }
                        }));
                    }
                    post(delegate {
                        progress.Visibility=hint.Visibility=Visibility.Collapsed;
                        status.Text=uninstall?"DASH удалён":"DASH установлен";
                        if(prepare) detail.Text=ready?"Файлы модуля Steam подготовлены. Вход в Steam выполняется отдельно.":
                            "Не удалось подготовить модуль Steam. Повторить загрузку можно в настройках DASH.";
                        next.Content=uninstall?"Закрыть":"Запустить";
                        setPhase(Phase.Finished);
                        next.Focus();
                    });
                }));
                worker.IsBackground=true;
                worker.SetApartmentState(ApartmentState.STA);
                worker.Start();
            } catch(Exception e){
                if(phase==Phase.Finished) MessageBox.Show(window,"Не удалось открыть DASH.\n"+e.Message,"DASH");
                else failed(e);
            }
        };
        return window;
    }

    [STAThread] static int Main(string[] args){
        bool silent=args.Length==2;
        try {
            if(silent && args[0]=="--extract" && !File.Exists(args[1])){Extract(args[1]);return 0;}
            if(silent && args[0]=="--upgrade") return Upgrade(int.Parse(args[1]),Environment.GetEnvironmentVariable(RolledBackVersion));
            if(silent)return 1;
            var app=new Application();
            bool removeOnly=Assembly.GetExecutingAssembly().GetManifestResourceInfo("DASH.exe")==null;
            return app.Run(Create(File.Exists(Exe),removeOnly));
        }catch(Exception e){if(!silent)MessageBox.Show(e.Message,"DASH");return 1;}
    }
}
